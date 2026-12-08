//! QuanOS filesystem: ATA-backed FAT16 + VFS.

pub mod fat16;
pub mod vfs;

use crate::block;
use crate::println;

pub fn init() {
    match block::init() {
        Ok(sectors) => {
            let drive = block::ata::active_drive();
            println!(
                "[ok] ATA drive {drive}: {} MiB ({} sectors)",
                (sectors as u64 * 512) / (1024 * 1024),
                sectors
            );
            for d in 0..2u8 {
                if d != drive && block::ata::drive_present(d) {
                    let n = block::ata::sector_count_drive(d);
                    println!(
                        "[ok] ATA drive {d}: {} MiB",
                        (n as u64 * 512) / (1024 * 1024)
                    );
                }
            }
        }
        Err(e) => {
            println!("[warn] ATA: {e} — filesystem unavailable");
            if crate::bus::pci::is_q35_host() {
                println!("[warn] Q35 machine: switch UTM to i440FX for IDE disks");
            }
            return;
        }
    }

    match vfs::init() {
        Ok(()) => {
            let free = vfs::free_kib();
            println!("[ok] fs: FAT16 mounted / ({free} KiB free)");
        }
        Err(e) => {
            println!("[warn] fs: {e} (blank disk is OK before install)");
        }
    }
}
