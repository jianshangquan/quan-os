use alloc::string::String;
use alloc::vec::Vec;
use pc_keyboard::DecodedKey;
use x86_64::instructions::port::Port;

use crate::console::{self, Color};
use crate::interrupts;
use crate::memory;
use crate::net::{self, Ipv4Addr};
use crate::usb;
use crate::{print, println};

const LINE_MAX: usize = 128;

pub fn run() -> ! {
    let mut line = String::new();
    prompt();

    loop {
        // Poll devices while idle (no MSI yet).
        net::poll();
        usb::poll();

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
            println!("  pci               list PCI devices");
            println!("  net               network status");
            println!("  ping <ip>         ICMP echo");
            println!("  udp <ip> <port> <msg>");
            println!("  usb               list USB devices");
            println!("  camera [start|stop|snap|status]");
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
            println!("page size: {} B (from .env)", memory::page_size());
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
            println!(
                "segmentation user rings: {}",
                if crate::gdt::user_segments_enabled() {
                    "enabled"
                } else {
                    "disabled"
                }
            );
        }
        "uptime" => {
            let ticks = interrupts::uptime_ticks();
            let secs = ticks / 100;
            let frac = ticks % 100;
            println!("uptime: {}.{:02} s ({} ticks)", secs, frac, ticks);
        }
        "pci" => {
            crate::pci::print_devices();
        }
        "net" => {
            for line in net::status_lines() {
                println!("{line}");
            }
        }
        "ping" => {
            if args.len() != 1 {
                println!("usage: ping <ip>");
                return;
            }
            match Ipv4Addr::parse(args[0]) {
                Some(ip) => match net::ping(ip) {
                    Ok(()) => {}
                    Err(e) => println!("ping failed: {e}"),
                },
                None => println!("bad ip"),
            }
        }
        "udp" => {
            if args.len() < 3 {
                println!("usage: udp <ip> <port> <msg...>");
                return;
            }
            let Some(ip) = Ipv4Addr::parse(args[0]) else {
                println!("bad ip");
                return;
            };
            let Ok(port) = args[1].parse::<u16>() else {
                println!("bad port");
                return;
            };
            let msg = args[2..].join(" ");
            match net::udp_send(ip, port, msg.as_bytes()) {
                Ok(()) => println!("udp sent {} bytes", msg.len()),
                Err(e) => println!("udp failed: {e}"),
            }
        }
        "usb" => {
            for line in usb::status_lines() {
                println!("{line}");
            }
        }
        "camera" => {
            let sub = args.first().copied().unwrap_or("status");
            match sub {
                "status" => {
                    for line in crate::usb::uvc_info() {
                        println!("{line}");
                    }
                }
                "start" => match crate::usb::camera_start() {
                    Ok(()) => {}
                    Err(e) => println!("camera: {e}"),
                },
                "stop" => {
                    crate::usb::camera_stop();
                    println!("camera: stopped");
                }
                "snap" => match crate::usb::camera_snap() {
                    Ok(()) => {}
                    Err(e) => println!("camera: {e}"),
                },
                other => println!("unknown camera subcommand: {other}"),
            }
        }
        "about" => {
            println!("QuanOS 0.1.0 — freestanding x86_64 kernel in Rust");
            println!("boot: BIOS + bootloader 0.11 | net/usb/camera: polling drivers");
        }
        "reboot" => {
            println!("rebooting...");
            unsafe {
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
