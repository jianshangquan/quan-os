//! Text install wizard (confirm → progress → reboot hint).

use pc_keyboard::DecodedKey;

use crate::block::ata;
use crate::console::{self, Color};
use crate::input;
use crate::{print, println};

/// Offer the wizard when the live ISO payload is present.
pub fn maybe_offer_on_boot() {
    if crate::boot::install_module().is_none() {
        return;
    }
    println!();
    if let Some(c) = console::CONSOLE.lock().as_mut() {
        c.set_fg(Color::CYAN);
    }
    println!("=== QuanOS Setup ===");
    if let Some(c) = console::CONSOLE.lock().as_mut() {
        c.set_fg(Color::WHITE);
    }
    println!("Live ISO detected. This is a text installer (not a GUI like Ubuntu).");
    println!();

    let drives = list_drives();
    if drives.is_empty() {
        print_no_disk_help();
        return;
    }

    println!("Type Y / Enter to start, N to skip.");
    println!("(No keyboard? Wait 8s to skip, or boot menu: auto-install.)");
    print!("Start installer now? [Y/n] ");
    // Timeout skips (not install) so a dead UTM keyboard still reaches quan>.
    if !confirm_default_yes_timeout_skip() {
        println!("Skipped. Run `install` later from the shell.");
        println!();
        return;
    }
    run(None);
}

/// Interactive install. `forced_drive` skips drive picking when set (e.g. `install 1`).
/// Cmdline / forced installs are noninteractive (no keyboard required).
pub fn run(forced_drive: Option<u8>) {
    let noninteractive = forced_drive.is_some();

    println!();
    if let Some(c) = console::CONSOLE.lock().as_mut() {
        c.set_fg(Color::CYAN);
    }
    println!("=== QuanOS Installer ===");
    if let Some(c) = console::CONSOLE.lock().as_mut() {
        c.set_fg(Color::WHITE);
    }

    let image = match crate::boot::install_module() {
        Some(img) => img,
        None => {
            println!("No install payload.");
            println!("Boot from dist/quan-os.iso (live CD), not the HDD image alone.");
            return;
        }
    };

    let drives = list_drives();
    if drives.is_empty() {
        print_no_disk_help();
        return;
    }

    println!();
    println!("Available disks:");
    for &(d, sectors) in &drives {
        let mib = (sectors as u64 * 512) / (1024 * 1024);
        let need = (image.len() as u64) / (1024 * 1024);
        let ok = if (sectors as u64) * 512 >= image.len() as u64 {
            "ok"
        } else {
            "TOO SMALL"
        };
        println!("  drive {d}: {mib} MiB  (need ≥ {need} MiB) [{ok}]");
    }
    println!();
    println!("Install size: {} MiB", image.len() / (1024 * 1024));

    let drive = if let Some(d) = forced_drive {
        if !ata::drive_present(d) {
            println!("Drive {d} is not present.");
            return;
        }
        d
    } else if drives.len() == 1 {
        drives[0].0
    } else {
        print!("Install to which drive? [");
        for (i, &(d, _)) in drives.iter().enumerate() {
            if i > 0 {
                print!("/");
            }
            print!("{d}");
        }
        print!("] ");
        match read_digit_choice(&drives) {
            Some(d) => d,
            None => {
                println!("cancelled.");
                return;
            }
        }
    };

    let capacity = ata::sector_count_drive(drive) as u64 * 512;
    if capacity < image.len() as u64 {
        println!(
            "Drive {drive} is too small ({} KiB; need ≥ {} MiB).",
            capacity / 1024,
            image.len() / (1024 * 1024)
        );
        println!("UTM: select that IDE drive → 调整大小… → at least 64 MiB → Save → reboot.");
        return;
    }

    println!();
    println!("WARNING: This will ERASE all data on IDE drive {drive}.");
    if noninteractive {
        println!("(cmdline) continuing without keyboard…");
    } else {
        print!("Type Y to continue (auto in 10s): ");
        if !confirm_yes_only() {
            println!("cancelled.");
            return;
        }
    }

    match write_image(drive, image) {
        Ok(n) => {
            println!();
            if let Some(c) = console::CONSOLE.lock().as_mut() {
                c.set_fg(Color::GREEN);
            }
            println!("Install complete ({n} bytes → drive {drive}).");
            if let Some(c) = console::CONSOLE.lock().as_mut() {
                c.set_fg(Color::WHITE);
            }
            println!();
            println!("Next steps:");
            println!("  1. Power off this VM");
            println!("  2. Remove / eject the CD (ISO)");
            println!("  3. Boot from the IDE disk");
            println!();
            if noninteractive {
                println!("(cmdline) done — power off, eject ISO, boot the IDE disk.");
            } else {
                print!("Reboot now? [y/N] ");
                if confirm_default_no() {
                    println!("rebooting...");
                    unsafe {
                        let mut port: x86_64::instructions::port::Port<u8> =
                            x86_64::instructions::port::Port::new(0x64);
                        port.write(0xFE);
                    }
                    super::commands::halt_forever();
                }
                println!("OK — halt or reboot when ready.");
            }
        }
        Err(e) => println!("install failed: {e}"),
    }
}

fn print_no_disk_help() {
    use crate::bus::pci;

    println!("No IDE hard disk found (CD alone is not enough).");
    println!();
    if pci::is_q35_host() {
        println!("This VM looks like Q35. QuanOS needs legacy IDE (i440FX).");
        println!("UTM System: Machine = pc / Intel i440FX (not Q35), UEFI off.");
    }
    if pci::has_ahci_or_sata() {
        println!("SATA/AHCI disk controller seen — not supported yet. Use IDE.");
    }
    if pci::has_virtio_blk() {
        println!("VirtIO disk seen — not supported. Set disk Interface = IDE.");
    }
    println!();
    println!("UTM checklist:");
    println!("  1. Machine: i440FX, UEFI off");
    println!("  2. Drives -> New -> Disk Image, Interface IDE");
    println!("  3. Resize disk to at least 64 MiB (not ~200 KB)");
    println!("  4. Keep ISO as CD/DVD, boot from CD");
    println!("  5. Save, start VM, run install");
    println!();
}

fn list_drives() -> alloc::vec::Vec<(u8, u32)> {
    let mut out = alloc::vec::Vec::new();
    for d in 0..2u8 {
        if ata::drive_present(d) {
            out.push((d, ata::sector_count_drive(d)));
        }
    }
    out
}

fn write_image(drive: u8, image: &[u8]) -> Result<usize, &'static str> {
    if image.len() % ata::SECTOR_SIZE != 0 {
        return Err("image not sector-aligned");
    }
    let prev = ata::active_drive();
    ata::select_drive(drive)?;

    let total = image.len() / ata::SECTOR_SIZE;
    let mut last_pct = 999u32;
    for (i, chunk) in image.chunks(ata::SECTOR_SIZE).enumerate() {
        let mut sector = [0u8; ata::SECTOR_SIZE];
        sector.copy_from_slice(chunk);
        if let Err(e) = ata::write_sector(i as u32, &sector) {
            let _ = ata::select_drive(prev);
            println!();
            return Err(e);
        }
        let pct = ((i + 1) as u64 * 100 / total as u64) as u32;
        if pct != last_pct && (pct % 2 == 0 || pct == 100 || i == 0) {
            last_pct = pct;
            draw_progress(pct);
        }
    }
    println!();
    let _ = ata::select_drive(prev);
    Ok(image.len())
}

fn draw_progress(pct: u32) {
    const WIDTH: u32 = 28;
    let filled = (pct * WIDTH) / 100;
    print!("\r  [");
    for i in 0..WIDTH {
        if i < filled {
            print!("#");
        } else {
            print!("-");
        }
    }
    print!("] {pct:3}%");
}

fn flush_keys() {
    input::clear_input();
}

fn wait_unicode() -> char {
    flush_keys();
    loop {
        x86_64::instructions::interrupts::enable_and_hlt();
        while let Some(key) = input::read_key() {
            match key {
                DecodedKey::Unicode(c) if c != '\0' => {
                    // Swallow bounce; leave hardware alone.
                    input::clear_input();
                    return c;
                }
                _ => {}
            }
        }
    }
}

/// Like wait_unicode, but after `timeout_ticks` (~100 Hz) returns `default`.
fn wait_unicode_or_timeout(timeout_ticks: u64, default: char) -> char {
    flush_keys();
    let start = crate::arch::interrupts::uptime_ticks();
    loop {
        // Poll without only-hlt so soft paths still run under load.
        x86_64::instructions::interrupts::enable();
        while let Some(key) = input::read_key() {
            match key {
                DecodedKey::Unicode(c) if c != '\0' => {
                    input::clear_input();
                    return c;
                }
                _ => {}
            }
        }
        if crate::arch::interrupts::uptime_ticks().wrapping_sub(start) >= timeout_ticks {
            input::clear_input();
            return default;
        }
        x86_64::instructions::hlt();
    }
}

fn confirm_default_yes_timeout_skip() -> bool {
    const TIMEOUT: char = '\u{1}';
    let c = wait_unicode_or_timeout(800, TIMEOUT);
    if c == TIMEOUT {
        println!("n (auto)");
        return false;
    }
    println!("{c}");
    !matches!(c, 'n' | 'N')
}

fn confirm_default_yes() -> bool {
    const TIMEOUT: char = '\u{1}';
    let c = wait_unicode_or_timeout(1500, TIMEOUT);
    if c == TIMEOUT {
        println!("y (auto)");
        return true;
    }
    println!("{c}");
    !matches!(c, 'n' | 'N')
}

fn confirm_default_no() -> bool {
    const TIMEOUT: char = '\u{1}';
    let c = wait_unicode_or_timeout(1000, TIMEOUT);
    if c == TIMEOUT {
        println!("n (auto)");
        return false;
    }
    println!("{c}");
    matches!(c, 'y' | 'Y' | '\n')
}

fn confirm_yes_only() -> bool {
    const TIMEOUT: char = '\u{1}';
    let c = wait_unicode_or_timeout(1000, TIMEOUT);
    if c == TIMEOUT {
        println!("Y (auto)");
        return true;
    }
    println!("{c}");
    matches!(c, 'y' | 'Y' | '\n')
}

fn read_digit_choice(drives: &[(u8, u32)]) -> Option<u8> {
    let c = wait_unicode();
    println!("{c}");
    if c == '\n' || c == '\r' || c == '\u{1b}' {
        return None;
    }
    let d = c.to_digit(10)? as u8;
    if drives.iter().any(|&(id, _)| id == d) {
        Some(d)
    } else {
        None
    }
}
