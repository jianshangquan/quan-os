//! ATA PIO primary IDE — master (drive 0) and slave (drive 1).

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use spin::Mutex;
use x86_64::instructions::port::Port;

const IO_BASE: u16 = 0x1F0;
const CTRL_BASE: u16 = 0x3F6;

const REG_DATA: u16 = IO_BASE;
const REG_ERROR: u16 = IO_BASE + 1;
const REG_SECTOR_COUNT: u16 = IO_BASE + 2;
const REG_LBA_LO: u16 = IO_BASE + 3;
const REG_LBA_MID: u16 = IO_BASE + 4;
const REG_LBA_HI: u16 = IO_BASE + 5;
const REG_DRIVE: u16 = IO_BASE + 6;
const REG_COMMAND: u16 = IO_BASE + 7;
const REG_STATUS: u16 = IO_BASE + 7;

const STATUS_ERR: u8 = 1 << 0;
const STATUS_DRQ: u8 = 1 << 3;
const STATUS_SRV: u8 = 1 << 4;
const STATUS_DF: u8 = 1 << 5;
const STATUS_RDY: u8 = 1 << 6;
const STATUS_BSY: u8 = 1 << 7;

const CMD_READ_SECTORS: u8 = 0x20;
const CMD_WRITE_SECTORS: u8 = 0x30;
const CMD_IDENTIFY: u8 = 0xEC;

pub const SECTOR_SIZE: usize = 512;

static READY: AtomicBool = AtomicBool::new(false);
static ACTIVE_DRIVE: AtomicU8 = AtomicU8::new(0);
static SECTORS: Mutex<[u32; 2]> = Mutex::new([0, 0]);
static DRIVE_PRESENT: Mutex<[bool; 2]> = Mutex::new([false, false]);

fn status() -> u8 {
    unsafe { Port::<u8>::new(REG_STATUS).read() }
}

fn wait_bsy_clear() -> Result<(), &'static str> {
    for _ in 0..1_000_000 {
        if status() & STATUS_BSY == 0 {
            return Ok(());
        }
    }
    Err("ata: BSY timeout")
}

fn wait_drq_or_err() -> Result<(), &'static str> {
    for _ in 0..1_000_000 {
        let s = status();
        if s & STATUS_ERR != 0 || s & STATUS_DF != 0 {
            let _ = unsafe { Port::<u8>::new(REG_ERROR).read() };
            return Err("ata: device error");
        }
        if s & STATUS_DRQ != 0 {
            return Ok(());
        }
    }
    Err("ata: DRQ timeout")
}

fn drive_head_byte(drive: u8, lba: u32) -> u8 {
    let d = if drive == 0 { 0xE0 } else { 0xF0 };
    d | ((lba >> 24) as u8 & 0x0F)
}

fn select_lba28(drive: u8, lba: u32, count: u8) {
    unsafe {
        Port::<u8>::new(REG_DRIVE).write(drive_head_byte(drive, lba));
        Port::<u8>::new(REG_SECTOR_COUNT).write(count);
        Port::<u8>::new(REG_LBA_LO).write(lba as u8);
        Port::<u8>::new(REG_LBA_MID).write((lba >> 8) as u8);
        Port::<u8>::new(REG_LBA_HI).write((lba >> 16) as u8);
    }
}

fn identify_drive(drive: u8) -> Result<u32, &'static str> {
    unsafe {
        Port::<u8>::new(CTRL_BASE).write(0x02);
        Port::<u8>::new(REG_DRIVE).write(if drive == 0 { 0xA0 } else { 0xB0 });
    }
    for _ in 0..4 {
        let _ = status();
    }
    wait_bsy_clear()?;

    unsafe {
        Port::<u8>::new(REG_SECTOR_COUNT).write(0);
        Port::<u8>::new(REG_LBA_LO).write(0);
        Port::<u8>::new(REG_LBA_MID).write(0);
        Port::<u8>::new(REG_LBA_HI).write(0);
        Port::<u8>::new(REG_COMMAND).write(CMD_IDENTIFY);
    }

    let s = status();
    if s == 0 {
        return Err("ata: no device");
    }
    wait_bsy_clear()?;
    let mid = unsafe { Port::<u8>::new(REG_LBA_MID).read() };
    let hi = unsafe { Port::<u8>::new(REG_LBA_HI).read() };
    if mid != 0 || hi != 0 {
        return Err("ata: not ATA disk");
    }
    wait_drq_or_err()?;

    let mut identify = [0u16; 256];
    unsafe {
        let mut data = Port::<u16>::new(REG_DATA);
        for w in identify.iter_mut() {
            *w = data.read();
        }
    }

    let sectors = identify[60] as u32 | ((identify[61] as u32) << 16);
    if sectors == 0 {
        return Err("ata: zero sectors");
    }
    Ok(sectors)
}

/// Probe primary master and slave. CD as master + HDD as slave is OK (live ISO).
pub fn init() -> Result<u32, &'static str> {
    let mut present = [false, false];
    let mut sectors = [0u32, 0];
    for d in 0..2u8 {
        match identify_drive(d) {
            Ok(n) => {
                present[d as usize] = true;
                sectors[d as usize] = n;
            }
            Err(_) => {}
        }
    }
    *DRIVE_PRESENT.lock() = present;
    *SECTORS.lock() = sectors;

    // Prefer master; fall back to slave when master is CD/ATAPI or empty.
    let default = if present[0] {
        0u8
    } else if present[1] {
        1u8
    } else {
        return Err("ata: no IDE disk (master/slave)");
    };

    ACTIVE_DRIVE.store(default, Ordering::SeqCst);
    READY.store(true, Ordering::SeqCst);
    Ok(sectors[default as usize])
}

pub fn is_ready() -> bool {
    READY.load(Ordering::SeqCst)
}

pub fn drive_present(drive: u8) -> bool {
    if drive > 1 {
        return false;
    }
    DRIVE_PRESENT.lock()[drive as usize]
}

pub fn sector_count() -> u32 {
    let d = ACTIVE_DRIVE.load(Ordering::SeqCst) as usize;
    SECTORS.lock()[d]
}

pub fn sector_count_drive(drive: u8) -> u32 {
    if drive > 1 {
        return 0;
    }
    SECTORS.lock()[drive as usize]
}

pub fn select_drive(drive: u8) -> Result<(), &'static str> {
    if drive > 1 || !drive_present(drive) {
        return Err("ata: drive not present");
    }
    ACTIVE_DRIVE.store(drive, Ordering::SeqCst);
    Ok(())
}

pub fn active_drive() -> u8 {
    ACTIVE_DRIVE.load(Ordering::SeqCst)
}

pub fn read_sector(lba: u32, buf: &mut [u8; SECTOR_SIZE]) -> Result<(), &'static str> {
    if !is_ready() {
        return Err("ata: not ready");
    }
    let drive = ACTIVE_DRIVE.load(Ordering::SeqCst);
    wait_bsy_clear()?;
    select_lba28(drive, lba, 1);
    unsafe {
        Port::<u8>::new(REG_COMMAND).write(CMD_READ_SECTORS);
    }
    wait_bsy_clear()?;
    wait_drq_or_err()?;

    unsafe {
        let mut data = Port::<u16>::new(REG_DATA);
        for chunk in buf.chunks_exact_mut(2) {
            let w = data.read();
            chunk[0] = w as u8;
            chunk[1] = (w >> 8) as u8;
        }
    }
    Ok(())
}

pub fn write_sector(lba: u32, buf: &[u8; SECTOR_SIZE]) -> Result<(), &'static str> {
    if !is_ready() {
        return Err("ata: not ready");
    }
    let drive = ACTIVE_DRIVE.load(Ordering::SeqCst);
    wait_bsy_clear()?;
    select_lba28(drive, lba, 1);
    unsafe {
        Port::<u8>::new(REG_COMMAND).write(CMD_WRITE_SECTORS);
    }
    wait_bsy_clear()?;
    wait_drq_or_err()?;

    unsafe {
        let mut data = Port::<u16>::new(REG_DATA);
        for chunk in buf.chunks_exact(2) {
            let w = chunk[0] as u16 | ((chunk[1] as u16) << 8);
            data.write(w);
        }
    }
    wait_bsy_clear()?;
    let s = status();
    if s & (STATUS_ERR | STATUS_DF) != 0 {
        return Err("ata: write failed");
    }
    let _ = STATUS_SRV | STATUS_RDY;
    Ok(())
}

pub fn read_sectors(lba: u32, buf: &mut [u8]) -> Result<(), &'static str> {
    if buf.len() % SECTOR_SIZE != 0 {
        return Err("ata: buffer not sector-aligned");
    }
    let count = buf.len() / SECTOR_SIZE;
    for i in 0..count {
        let mut sector = [0u8; SECTOR_SIZE];
        read_sector(lba + i as u32, &mut sector)?;
        let start = i * SECTOR_SIZE;
        buf[start..start + SECTOR_SIZE].copy_from_slice(&sector);
    }
    Ok(())
}

pub fn write_sectors(lba: u32, buf: &[u8]) -> Result<(), &'static str> {
    if buf.len() % SECTOR_SIZE != 0 {
        return Err("ata: buffer not sector-aligned");
    }
    let count = buf.len() / SECTOR_SIZE;
    for i in 0..count {
        let start = i * SECTOR_SIZE;
        let mut sector = [0u8; SECTOR_SIZE];
        sector.copy_from_slice(&buf[start..start + SECTOR_SIZE]);
        write_sector(lba + i as u32, &sector)?;
    }
    Ok(())
}
