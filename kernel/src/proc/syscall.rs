//! int 0x80 syscall ABI: rax=number, rdi/rsi/rdx=args; rax=return.

use core::arch::naked_asm;
use x86_64::structures::idt::InterruptDescriptorTable;
use x86_64::PrivilegeLevel;
use x86_64::VirtAddr;

use crate::print;
use crate::proc;

#[repr(C)]
struct SysArgs {
    num: u64,
    a0: u64,
    a1: u64,
    a2: u64,
}

static mut SYSCALL_IDT_SLOT_INIT: bool = false;

pub fn init() {
    // IDT entry installed from interrupts::init_idt via init_idt_syscall.
    unsafe {
        SYSCALL_IDT_SLOT_INIT = true;
    }
}

pub fn init_idt_syscall(idt: &mut InterruptDescriptorTable) {
    unsafe {
        idt[0x80]
            .set_handler_addr(VirtAddr::new(syscall_trampoline as *const () as usize as u64))
            .set_privilege_level(PrivilegeLevel::Ring3);
    }
}

#[unsafe(naked)]
unsafe extern "C" fn syscall_trampoline() {
    naked_asm!(
        "cli",
        "sub rsp, 32",
        "mov qword ptr [rsp], rax",
        "mov qword ptr [rsp+8], rdi",
        "mov qword ptr [rsp+16], rsi",
        "mov qword ptr [rsp+24], rdx",
        "mov rdi, rsp",
        "call {dispatch}",
        // exit never returns; other syscalls return result in rax
        "add rsp, 32",
        "iretq",
        dispatch = sym syscall_dispatch,
    );
}

#[no_mangle]
unsafe extern "C" fn syscall_dispatch(args: *mut SysArgs) -> u64 {
    let a = &*args;
    match a.num {
        0 => {
            // exit(code)
            proc::finish_exit(a.a0);
        }
        1 => {
            // write(fd, buf, len) — only fd=1 (stdout)
            if a.a0 != 1 {
                return u64::MAX;
            }
            let buf = core::slice::from_raw_parts(a.a1 as *const u8, a.a2 as usize);
            for &b in buf {
                if b == b'\n' {
                    print!("\n");
                } else if (0x20..0x7f).contains(&b) || b == b'\t' {
                    print!("{}", b as char);
                }
            }
            a.a2
        }
        2 => {
            // yield — cooperative no-op for now
            0
        }
        _ => u64::MAX,
    }
}
