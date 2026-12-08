use alloc::string::String;
use alloc::vec::Vec;
use pc_keyboard::DecodedKey;
use x86_64::instructions::port::Port;

use crate::console::{self, Color};
use crate::interrupts;
use crate::memory;
use crate::{print, println};

const LINE_MAX: usize = 128;

pub fn run() -> ! {
    let mut line = String::new();
    prompt();

    loop {
        x86_64::instructions::interrupts::enable_and_hlt();

        while let Some(key) = crate::keyboard::read_key() {
            match key {
                DecodedKey::Unicode(c) => handle_char(c, &mut line),
                DecodedKey::RawKey(_) => {}
            }
        }
    }
}

fn prompt() {
    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(Color::GREEN);
    }
    print!("quan> ");
    if let Some(console) = console::CONSOLE.lock().as_mut() {
        console.set_fg(Color::WHITE);
    }
}

fn handle_char(c: char, line: &mut String) {
    match c {
        '\n' => {
            println!();
            execute(line);
            line.clear();
            prompt();
        }
        '\u{8}' => {
            if line.pop().is_some() {
                print!("\x08");
            }
        }
        c if !c.is_control() && line.len() < LINE_MAX => {
            line.push(c);
            print!("{}", c);
        }
        _ => {}
    }
}

fn execute(line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }

    let mut parts = line.split_whitespace();
    let cmd = parts.next().unwrap_or("");
    let args: Vec<&str> = parts.collect();

    match cmd {
        "help" => {
            println!("Commands:");
            println!("  help              show this list");
            println!("  echo [text]       print text");
            println!("  clear             clear the screen");
            println!("  mem               show memory info");
            println!("  uptime            show ticks since boot");
            println!("  about             QuanOS info");
            println!("  reboot            reboot the machine");
            println!("  halt              halt the CPU");
        }
        "echo" => {
            if args.is_empty() {
                println!();
            } else {
                println!("{}", args.join(" "));
            }
        }
        "clear" => {
            console::clear();
        }
        "mem" => {
            let usable = memory::usable_memory_bytes();
            let (heap_size, heap_ok) = memory::heap_info();
            println!(
                "usable RAM: {} KiB ({} bytes)",
                usable / 1024,
                usable
            );
            println!(
                "kernel heap: {} KiB at {:#x} ({})",
                heap_size / 1024,
                memory::HEAP_START,
                if heap_ok { "ready" } else { "not ready" }
            );
        }
        "uptime" => {
            let ticks = interrupts::uptime_ticks();
            let secs = ticks / 100;
            let frac = ticks % 100;
            println!("uptime: {}.{:02} s ({} ticks)", secs, frac, ticks);
        }
        "about" => {
            println!("QuanOS 0.1.0 — freestanding x86_64 kernel in Rust");
            println!("boot: BIOS + bootloader 0.11 | console: framebuffer + serial");
        }
        "reboot" => {
            println!("rebooting...");
            unsafe {
                // Pulse the keyboard controller reset line.
                let mut port: Port<u8> = Port::new(0x64);
                port.write(0xFE);
            }
            halt_forever();
        }
        "halt" => {
            println!("halting.");
            halt_forever();
        }
        other => {
            println!("unknown command: {other} (try `help`)");
        }
    }
}

fn halt_forever() -> ! {
    x86_64::instructions::interrupts::disable();
    loop {
        x86_64::instructions::hlt();
    }
}
