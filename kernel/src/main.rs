#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

// Sysroot `alloc` for freestanding heap types (Vec/String). Required with #![no_std].
extern crate alloc;

use core::panic::PanicInfo;

mod arch;
mod block;
mod boot;
mod bus;
mod camera;
mod config;
mod console;
mod fs;
mod input;
mod mem;
mod net;
mod proc;
mod shell;
mod usb;

#[no_mangle]
pub extern "C" fn kmain() -> ! {
    console::serial::init();

    let boot_info = boot::init();
    if console::CONSOLE.lock().is_none() {
        serial_println!("[warn] no framebuffer — serial console only");
    }

    // First-boot banner from design/quan-os.txt (baked in at compile time).
    const BANNER: &str = include_str!("../../design/quan-os.txt");
    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(console::Color::CYAN);
    }
    for line in BANNER.lines() {
        if line.chars().all(|c| c.is_whitespace()) {
            continue;
        }
        println!("{line}");
    }
    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(console::Color::WHITE);
    }
    println!("  QuanOS 0.1.0 - freestanding x86_64 kernel");
    println!();

    arch::gdt::init();
    arch::interrupts::init_idt();
    println!(
        "[ok] IDT - page={} B heap={} MiB @ {:#x}",
        config::PAGE_SIZE,
        config::HEAP_SIZE / (1024 * 1024),
        config::HEAP_START
    );

    let phys_offset = x86_64::VirtAddr::new(boot_info.hhdm_offset);
    let mut mapper = unsafe { mem::init(phys_offset) };
    let mut frame_allocator = unsafe { mem::BootInfoFrameAllocator::init(boot_info) };

    mem::init_heap(&mut mapper, &mut frame_allocator).expect("heap init failed");
    println!(
        "[ok] heap {} KiB | usable RAM {} KiB",
        mem::HEAP_SIZE / 1024,
        mem::usable_memory_bytes() / 1024
    );

    // Legacy/local APIC + common high PCI hole (i440FX).
    for (start, end) in [
        (0xfec0_0000u64, 0xff00_0000u64),
        (0xfe00_0000u64, 0xfec0_0000u64),
        (0xe000_0000u64, 0xf000_0000u64),
    ] {
        let _ = mem::map_physical_range(&mut mapper, &mut frame_allocator, phys_offset, start, end);
    }
    println!("[ok] legacy MMIO windows mapped");

    bus::init();
    bus::print_devices();
    // Q35/virtio often put BARs at 0xc0000000+ — map each BAR explicitly.
    bus::pci::map_mmio_bars(&mut mapper, &mut frame_allocator, phys_offset);

    mem::dma::init(phys_offset, frame_allocator);

    net::init();
    usb::init();
    fs::init();

    proc::init(phys_offset);

    arch::interrupts::init_pics();
    arch::interrupts::init_pit();
    input::init();
    x86_64::instructions::interrupts::enable();
    println!("[ok] PIC + PIT + PS/2 + interrupts");
    println!();
    println!("Type `help` for commands.");
    println!("(If keys fail: capture mouse in UTM, or type in Serial.)");
    println!();

    shell::run();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    console::serial::force_unlock();
    console::force_unlock();
    println!("KERNEL PANIC: {info}");
    x86_64::instructions::interrupts::disable();
    loop {
        x86_64::instructions::hlt();
    }
}
