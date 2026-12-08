//! Shell command dispatch.

use alloc::vec::Vec;
use x86_64::instructions::port::Port;

use crate::arch::interrupts;
use crate::console::{self, Color};
use crate::fs::vfs;
use crate::mem;
use crate::net::{self, Ipv4Addr};
use crate::usb;
use crate::{print, println};

pub(crate) fn execute(line: &str) {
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
            println!("  pwd / cd / ls / cat / write / touch / mkdir / rm");
            println!("  exec <file>       run userspace ELF from FAT");
            println!("  nano [file]       userspace text editor (Ctrl+O save, Ctrl+X exit)");
            println!("  install [drive]   text setup wizard → write OS to IDE disk");
            println!("  reboot            reboot the machine");
            println!("  halt              halt the CPU");
            println!("Editing: Shift+Arrows select | Ctrl+A all");
            println!("         Ctrl+C copy | Ctrl+X cut | Ctrl+V paste");
        }
        "pwd" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
            } else {
                println!("{}", vfs::pwd());
            }
        }
        "cd" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
                return;
            }
            let path = args.first().copied().unwrap_or("/");
            match vfs::cd(path) {
                Ok(()) => {}
                Err(e) => println!("cd: {e}"),
            }
        }
        "ls" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
                return;
            }
            match vfs::ls(args.first().copied()) {
                Ok(entries) => {
                    for e in entries {
                        if e.name == "." || e.name == ".." {
                            continue;
                        }
                        if e.is_dir() {
                            println!("{}/", e.name);
                        } else {
                            println!("{}\t{} B", e.name, e.size);
                        }
                    }
                }
                Err(e) => println!("ls: {e}"),
            }
        }
        "cat" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
                return;
            }
            if args.len() != 1 {
                println!("usage: cat <file>");
                return;
            }
            match vfs::cat(args[0]) {
                Ok(data) => {
                    for &b in &data {
                        if b == b'\n' {
                            println!();
                        } else if (0x20..0x7F).contains(&b) || b == b'\t' {
                            print!("{}", b as char);
                        } else {
                            print!(".");
                        }
                    }
                    if data.last().copied() != Some(b'\n') {
                        println!();
                    }
                }
                Err(e) => println!("cat: {e}"),
            }
        }
        "write" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
                return;
            }
            if args.len() < 2 {
                println!("usage: write <file> <text...>");
                return;
            }
            let mut text = args[1..].join(" ");
            text.push('\n');
            match vfs::write_file(args[0], text.as_bytes()) {
                Ok(()) => println!("wrote {} B", text.len()),
                Err(e) => println!("write: {e}"),
            }
        }
        "touch" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
                return;
            }
            if args.len() != 1 {
                println!("usage: touch <file>");
                return;
            }
            match vfs::touch(args[0]) {
                Ok(()) => {}
                Err(e) => println!("touch: {e}"),
            }
        }
        "mkdir" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
                return;
            }
            if args.len() != 1 {
                println!("usage: mkdir <dir>");
                return;
            }
            match vfs::mkdir(args[0]) {
                Ok(()) => {}
                Err(e) => println!("mkdir: {e}"),
            }
        }
        "rm" => {
            if !vfs::mounted() {
                println!("fs: not mounted");
                return;
            }
            if args.len() != 1 {
                println!("usage: rm <path>");
                return;
            }
            match vfs::rm(args[0]) {
                Ok(()) => {}
                Err(e) => println!("rm: {e}"),
            }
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
            let usable = mem::usable_memory_bytes();
            let (heap_size, heap_ok) = mem::heap_info();
            println!("page size: {} B (from .env)", mem::page_size());
            println!(
                "usable RAM: {} KiB ({} bytes)",
                usable / 1024,
                usable
            );
            println!(
                "kernel heap: {} KiB at {:#x} ({})",
                heap_size / 1024,
                mem::HEAP_START,
                if heap_ok { "ready" } else { "not ready" }
            );
            println!(
                "segmentation user rings: {}",
                if crate::arch::gdt::user_segments_enabled() {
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
            crate::bus::print_devices();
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
        "exec" => {
            if args.is_empty() {
                println!("usage: exec <file> [args…]");
                return;
            }
            match crate::proc::exec(args[0], &args[1..]) {
                Ok(code) => println!("exit status {code}"),
                Err(e) => println!("exec: {e}"),
            }
        }
        "nano" => {
            let file = args.first().copied().unwrap_or("UNTITLED");
            match crate::proc::exec("NANO", &[file]) {
                Ok(code) => {
                    if code != 0 {
                        println!("nano: exit status {code}");
                    }
                }
                Err(e) => println!("nano: {e} (is NANO on the FAT volume?)"),
            }
        }
        "install" => {
            let drive = args.first().and_then(|s| s.parse().ok());
            super::wizard::run(drive);
        }
        "about" => {
            const BANNER: &str = include_str!("../../../design/quan-os.txt");
            if let Some(c) = console::CONSOLE.lock().as_mut() {
                c.set_fg(Color::CYAN);
            }
            for line in BANNER.lines() {
                if line.chars().all(|ch| ch.is_whitespace()) {
                    continue;
                }
                println!("{line}");
            }
            if let Some(c) = console::CONSOLE.lock().as_mut() {
                c.set_fg(Color::WHITE);
            }
            println!("QuanOS 0.1.0 - freestanding x86_64 kernel in Rust");
            println!("boot: BIOS + Limine | net/usb/camera: polling drivers");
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

pub(crate) fn halt_forever() -> ! {
    x86_64::instructions::interrupts::disable();
    loop {
        x86_64::instructions::hlt();
    }
}

