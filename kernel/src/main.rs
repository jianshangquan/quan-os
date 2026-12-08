#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

extern crate alloc;

use bootloader_api::config::{BootloaderConfig, Mapping};
use bootloader_api::{entry_point, BootInfo};
use core::panic::PanicInfo;

mod console;
mod font;
mod gdt;
mod interrupts;
mod keyboard;
mod memory;
mod serial;
mod shell;

pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    config
};

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    serial::init();

    let framebuffer = boot_info.framebuffer.as_mut().expect("no framebuffer");
    console::init(framebuffer);

    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(console::Color::CYAN);
    }
    println!("================================");
    println!("  QuanOS 0.1.0");
    println!("  freestanding x86_64 kernel");
    println!("================================");
    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(console::Color::WHITE);
    }
    println!();

    gdt::init();
    interrupts::init_idt();
    println!("[ok] GDT + IDT");

    let phys_offset = boot_info
        .physical_memory_offset
        .into_option()
        .expect("physical memory not mapped");
    let mut mapper = unsafe { memory::init(x86_64::VirtAddr::new(phys_offset)) };
    let mut frame_allocator =
        unsafe { memory::BootInfoFrameAllocator::init(&boot_info.memory_regions) };

    memory::init_heap(&mut mapper, &mut frame_allocator).expect("heap init failed");
    println!(
        "[ok] heap {} KiB | usable RAM {} KiB",
        memory::HEAP_SIZE / 1024,
        memory::usable_memory_bytes() / 1024
    );

    interrupts::init_pics();
    interrupts::init_pit();
    x86_64::instructions::interrupts::enable();
    println!("[ok] PIC + PIT + interrupts");
    println!();
    println!("Type `help` for commands.");
    println!();

    shell::run();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial::force_unlock();
    console::force_unlock();
    println!("KERNEL PANIC: {info}");
    x86_64::instructions::interrupts::disable();
    loop {
        x86_64::instructions::hlt();
    }
}
