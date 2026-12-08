//! Minimal process model: ELF load, ring-3 enter, int 0x80 syscalls.

mod elf;
mod syscall;

use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB,
    Translate,
};
use x86_64::VirtAddr;

use alloc::string::String;
use alloc::vec::Vec;

use crate::arch::gdt;
use crate::fs::vfs;
use crate::mem::dma;
use crate::println;

pub use syscall::init_idt_syscall;

static PHYS_OFFSET: Mutex<Option<VirtAddr>> = Mutex::new(None);
static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);
static KERNEL_RSP: AtomicU64 = AtomicU64::new(0);
static USER_EXIT_CODE: AtomicU64 = AtomicU64::new(0);
static EXEC_ARGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

const USER_STACK_TOP: u64 = 0x0000_7FFF_FFFF_F000;
const USER_STACK_PAGES: usize = 16;

pub fn init(phys_offset: VirtAddr) {
    *PHYS_OFFSET.lock() = Some(phys_offset);
    let (frame, _) = Cr3::read();
    KERNEL_CR3.store(frame.start_address().as_u64(), Ordering::SeqCst);
    syscall::init();
    println!("[ok] proc: syscalls (int 0x80) ready");
}

fn phys_offset() -> VirtAddr {
    PHYS_OFFSET.lock().expect("proc: phys offset")
}

fn alloc_zeroed_frame() -> Result<PhysFrame, &'static str> {
    let frame = dma::allocate_frame().ok_or("proc: out of frames")?;
    let virt = dma::phys_to_virt(frame.start_address());
    unsafe {
        core::ptr::write_bytes(virt.as_mut_ptr::<u8>(), 0, 4096);
    }
    Ok(frame)
}

unsafe fn active_l4(offset: VirtAddr) -> &'static mut PageTable {
    let (frame, _) = Cr3::read();
    let virt = offset + frame.start_address().as_u64();
    &mut *(virt.as_mut_ptr() as *mut PageTable)
}

unsafe fn table_at(frame: PhysFrame, offset: VirtAddr) -> &'static mut PageTable {
    let virt = offset + frame.start_address().as_u64();
    &mut *(virt.as_mut_ptr() as *mut PageTable)
}

fn create_user_mapper() -> Result<(OffsetPageTable<'static>, PhysFrame), &'static str> {
    let offset = phys_offset();
    let new_l4_frame = alloc_zeroed_frame()?;
    unsafe {
        let new_l4 = table_at(new_l4_frame, offset);
        let cur = active_l4(offset);
        // Copy every present PML4 entry (not only the higher half). The kernel
        // heap lives at a low canonical address; syscalls still run on this CR3
        // and need those maps. Kernel pages stay non-user-accessible.
        for i in 0..512 {
            if !cur[i].is_unused() {
                new_l4[i] = cur[i].clone();
            }
        }
        let mapper = OffsetPageTable::new(new_l4, offset);
        Ok((mapper, new_l4_frame))
    }
}

struct FrameAllocShim;
unsafe impl FrameAllocator<Size4KiB> for FrameAllocShim {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        dma::allocate_frame()
    }
}

fn map_user_range(
    mapper: &mut OffsetPageTable,
    start: VirtAddr,
    size: usize,
    writable: bool,
) -> Result<(), &'static str> {
    let mut flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
    if writable {
        flags |= PageTableFlags::WRITABLE;
    }
    let start_page = Page::containing_address(start);
    let end_page = Page::containing_address(start + (size as u64).saturating_sub(1));
    let mut fa = FrameAllocShim;
    use x86_64::structures::paging::mapper::MapToError;
    for page in Page::range_inclusive(start_page, end_page) {
        if mapper.translate_page(page).is_ok() {
            // ELF segments often share a page (rodata|data). Upgrade to writable
            // when a later PT_LOAD needs it.
            if writable {
                unsafe {
                    mapper
                        .update_flags(page, flags)
                        .map_err(|_| "proc: update_flags")?
                        .flush();
                }
            }
            continue;
        }
        let frame = fa.allocate_frame().ok_or("proc: map OOM")?;
        let virt = dma::phys_to_virt(frame.start_address());
        unsafe {
            core::ptr::write_bytes(virt.as_mut_ptr::<u8>(), 0, 4096);
            match mapper.map_to(page, frame, flags, &mut fa) {
                Ok(flush) => flush.flush(),
                Err(MapToError::PageAlreadyMapped(_)) => {}
                Err(_) => return Err("proc: map_to"),
            }
        }
    }
    Ok(())
}

fn write_user(mapper: &OffsetPageTable, dest: VirtAddr, data: &[u8]) -> Result<(), &'static str> {
    let offset = phys_offset();
    let mut written = 0usize;
    while written < data.len() {
        let addr = dest + written as u64;
        let page = Page::<Size4KiB>::containing_address(addr);
        let frame = mapper
            .translate_page(page)
            .map_err(|_| "proc: translate")?;
        let page_off = (addr.as_u64() & 0xfff) as usize;
        let virt = offset + frame.start_address().as_u64() + page_off as u64;
        let space = 4096 - page_off;
        let take = (data.len() - written).min(space);
        unsafe {
            core::ptr::copy_nonoverlapping(data[written..].as_ptr(), virt.as_mut_ptr(), take);
        }
        written += take;
    }
    Ok(())
}

pub fn kernel_cr3() -> u64 {
    KERNEL_CR3.load(Ordering::SeqCst)
}

pub fn exec_argc() -> usize {
    EXEC_ARGS.lock().len()
}

pub fn exec_arg(index: usize) -> Option<String> {
    EXEC_ARGS.lock().get(index).cloned()
}

/// Load `path` from FAT, enter ring 3, return process exit code.
/// `args` is exposed to the process via syscalls argc/arg (index 0 = path).
pub fn exec(path: &str, args: &[&str]) -> Result<u64, &'static str> {
    if !gdt::user_segments_enabled() {
        return Err("proc: user segments disabled");
    }
    let (user_cs, user_ds) = gdt::user_selectors().ok_or("proc: no user selectors")?;

    {
        let mut stored = EXEC_ARGS.lock();
        stored.clear();
        stored.push(String::from(path));
        for a in args {
            stored.push(String::from(*a));
        }
    }

    let image;
    let image_ref: &[u8] = if let Ok(v) = vfs::cat(path) {
        image = v;
        &image
    } else if let Some(m) = crate::boot::user_program_module(path) {
        m
    } else {
        return Err("proc: program not found (FAT or Limine module)");
    };
    let loaded = elf::parse_loadable(image_ref)?;

    let (mut mapper, l4_frame) = create_user_mapper()?;

    for seg in &loaded.segments {
        let map_start = VirtAddr::new(seg.vaddr & !0xfff);
        let map_end = seg.vaddr + seg.mem_size as u64;
        let map_size = (map_end - map_start.as_u64()) as usize;
        map_user_range(&mut mapper, map_start, map_size, seg.writable)?;
        if !seg.file_data.is_empty() {
            write_user(&mapper, VirtAddr::new(seg.vaddr), seg.file_data)?;
        }
    }

    let stack_size = USER_STACK_PAGES * 4096;
    let stack_bottom = VirtAddr::new(USER_STACK_TOP - stack_size as u64);
    map_user_range(&mut mapper, stack_bottom, stack_size, true)?;

    let user_cr3 = l4_frame.start_address().as_u64();
    USER_EXIT_CODE.store(0, Ordering::SeqCst);

    let exit = unsafe {
        enter_ring3(
            loaded.entry,
            USER_STACK_TOP,
            user_cs.0 as u64,
            user_ds.0 as u64,
            user_cr3,
        )
    };
    Ok(exit)
}

#[unsafe(naked)]
unsafe extern "C" fn enter_ring3(
    entry: u64,
    stack: u64,
    user_cs: u64,
    user_ds: u64,
    user_cr3: u64,
) -> u64 {
    // SysV: rdi, rsi, rdx, rcx, r8
    core::arch::naked_asm!(
        "push rbp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov [{kernel_rsp_sym}], rsp",
        "mov cr3, r8",
        "mov ax, cx",
        "mov ds, ax",
        "mov es, ax",
        "mov fs, ax",
        "mov gs, ax",
        "push rcx",
        "push rsi",
        "push 0x202",
        "push rdx",
        "push rdi",
        "iretq",
        kernel_rsp_sym = sym KERNEL_RSP,
    );
}

/// Called from the syscall trampoline on exit — restores kernel CR3 and returns to `exec`.
pub unsafe fn finish_exit(code: u64) -> ! {
    USER_EXIT_CODE.store(code, Ordering::SeqCst);
    let cr3 = KERNEL_CR3.load(Ordering::SeqCst);
    core::arch::asm!(
        "mov cr3, {cr3}",
        "mov rsp, [{rsp_sym}]",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "mov rax, [{code_sym}]",
        "ret",
        cr3 = in(reg) cr3,
        rsp_sym = sym KERNEL_RSP,
        code_sym = sym USER_EXIT_CODE,
        options(noreturn),
    );
}
