//! Intel 82540EM (e1000) polling driver.

use core::ptr::{read_volatile, write_volatile};

use crate::bus::{self as pci, PciDevice};
use crate::mem::dma::{self, DmaBuffer};
use crate::println;

use super::ethernet::MacAddr;

const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_EERD: usize = 0x0014;
const REG_ICR: usize = 0x00C0;
const REG_IMS: usize = 0x00D0;
const REG_IMC: usize = 0x00D8;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_TIPG: usize = 0x0410;
const REG_RDBAL: usize = 0x2800;
const REG_RDBAH: usize = 0x2804;
const REG_RDLEN: usize = 0x2808;
const REG_RDH: usize = 0x2810;
const REG_RDT: usize = 0x2818;
const REG_TDBAL: usize = 0x3800;
const REG_TDBAH: usize = 0x3804;
const REG_TDLEN: usize = 0x3808;
const REG_TDH: usize = 0x3810;
const REG_TDT: usize = 0x3818;
const REG_RAL: usize = 0x5400;
const REG_RAH: usize = 0x5404;
const REG_MTA: usize = 0x5200;

const RCTL_EN: u32 = 1 << 1;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_BSIZE_2048: u32 = 0;
const RCTL_SECRC: u32 = 1 << 26;

const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;

const RX_DESC_COUNT: usize = 32;
const TX_DESC_COUNT: usize = 8;
const RX_BUF_SIZE: usize = 2048;

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct RxDesc {
    addr: u64,
    length: u16,
    checksum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct TxDesc {
    addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

pub struct E1000 {
    mmio: usize,
    mac: MacAddr,
    rx_descs: DmaBuffer,
    tx_descs: DmaBuffer,
    rx_bufs: [DmaBuffer; RX_DESC_COUNT],
    tx_bufs: [DmaBuffer; TX_DESC_COUNT],
    rx_tail: u16,
    tx_tail: u16,
}

pub fn probe() -> Option<PciDevice> {
    pci::devices().into_iter().find(|d| {
        d.vendor_id == pci::VENDOR_INTEL
            && (d.device_id == pci::DEVICE_E1000 || d.device_id == pci::DEVICE_E1000_82545)
    })
}

impl E1000 {
    pub fn init(dev: PciDevice) -> Result<Self, &'static str> {
        pci::enable_bus_master_mmio(dev.addr);
        let (bar, is_io, _) = pci::read_bar(dev.addr, 0).ok_or("e1000: no BAR0")?;
        if is_io {
            return Err("e1000: BAR0 is I/O");
        }
        let mmio = dma::phys_to_virt(bar).as_u64() as usize;

        let mut rx_descs = dma::alloc_zeroed(core::mem::size_of::<RxDesc>() * RX_DESC_COUNT)
            .ok_or("e1000: rx desc alloc")?;
        let mut tx_descs = dma::alloc_zeroed(core::mem::size_of::<TxDesc>() * TX_DESC_COUNT)
            .ok_or("e1000: tx desc alloc")?;

        let mut rx_bufs_arr: [Option<DmaBuffer>; RX_DESC_COUNT] = [const { None }; RX_DESC_COUNT];
        for i in 0..RX_DESC_COUNT {
            rx_bufs_arr[i] = Some(dma::alloc_pages(1).ok_or("e1000: rx buf")?);
        }
        let mut rx_bufs: [DmaBuffer; RX_DESC_COUNT] =
            unsafe { core::mem::zeroed() };
        for i in 0..RX_DESC_COUNT {
            rx_bufs[i] = rx_bufs_arr[i].take().unwrap();
        }

        let mut tx_bufs_arr: [Option<DmaBuffer>; TX_DESC_COUNT] = [const { None }; TX_DESC_COUNT];
        for i in 0..TX_DESC_COUNT {
            tx_bufs_arr[i] = Some(dma::alloc_pages(1).ok_or("e1000: tx buf")?);
        }
        let mut tx_bufs: [DmaBuffer; TX_DESC_COUNT] =
            unsafe { core::mem::zeroed() };
        for i in 0..TX_DESC_COUNT {
            tx_bufs[i] = tx_bufs_arr[i].take().unwrap();
        }

        // Disable interrupts
        write_reg(mmio, REG_IMC, 0xFFFF_FFFF);
        let _ = read_reg(mmio, REG_ICR);

        // Reset
        let mut ctrl = read_reg(mmio, REG_CTRL);
        ctrl |= 1 << 26; // RST
        write_reg(mmio, REG_CTRL, ctrl);
        for _ in 0..10_000 {
            core::hint::spin_loop();
        }

        write_reg(mmio, REG_IMC, 0xFFFF_FFFF);
        let _ = read_reg(mmio, REG_ICR);

        let mac = read_mac(mmio);

        // Clear MTA
        for i in 0..128 {
            write_reg(mmio, REG_MTA + i * 4, 0);
        }

        // RX ring
        let rx_ptr = rx_descs.virt.as_mut_ptr::<RxDesc>();
        for i in 0..RX_DESC_COUNT {
            unsafe {
                let desc = &mut *rx_ptr.add(i);
                *desc = RxDesc {
                    addr: rx_bufs[i].phys.as_u64(),
                    length: 0,
                    checksum: 0,
                    status: 0,
                    errors: 0,
                    special: 0,
                };
            }
        }
        write_reg(mmio, REG_RDBAL, (rx_descs.phys.as_u64() & 0xFFFF_FFFF) as u32);
        write_reg(mmio, REG_RDBAH, (rx_descs.phys.as_u64() >> 32) as u32);
        write_reg(
            mmio,
            REG_RDLEN,
            (RX_DESC_COUNT * core::mem::size_of::<RxDesc>()) as u32,
        );
        write_reg(mmio, REG_RDH, 0);
        write_reg(mmio, REG_RDT, (RX_DESC_COUNT - 1) as u32);

        // TX ring
        let tx_ptr = tx_descs.virt.as_mut_ptr::<TxDesc>();
        for i in 0..TX_DESC_COUNT {
            unsafe {
                let desc = &mut *tx_ptr.add(i);
                *desc = TxDesc {
                    addr: 0,
                    length: 0,
                    cso: 0,
                    cmd: 0,
                    status: 1, // DD
                    css: 0,
                    special: 0,
                };
            }
        }
        write_reg(mmio, REG_TDBAL, (tx_descs.phys.as_u64() & 0xFFFF_FFFF) as u32);
        write_reg(mmio, REG_TDBAH, (tx_descs.phys.as_u64() >> 32) as u32);
        write_reg(
            mmio,
            REG_TDLEN,
            (TX_DESC_COUNT * core::mem::size_of::<TxDesc>()) as u32,
        );
        write_reg(mmio, REG_TDH, 0);
        write_reg(mmio, REG_TDT, 0);

        write_reg(mmio, REG_TCTL, TCTL_EN | TCTL_PSP | (0x10 << 4) | (0x40 << 12));
        write_reg(mmio, REG_TIPG, 10 | (8 << 10) | (6 << 20));

        write_reg(
            mmio,
            REG_RCTL,
            RCTL_EN | RCTL_BAM | RCTL_BSIZE_2048 | RCTL_SECRC | (1 << 4) | (1 << 5),
        );

        // Program MAC into RAL/RAH
        let low = u32::from_le_bytes([mac.0[0], mac.0[1], mac.0[2], mac.0[3]]);
        let high = u32::from_le_bytes([mac.0[4], mac.0[5], 0, 0]) | (1 << 31);
        write_reg(mmio, REG_RAL, low);
        write_reg(mmio, REG_RAH, high);

        write_reg(mmio, REG_IMS, 0); // no IRQs — polling
        let _ = read_reg(mmio, REG_STATUS);

        let _ = &mut rx_descs;
        let _ = &mut tx_descs;

        Ok(Self {
            mmio,
            mac,
            rx_descs,
            tx_descs,
            rx_bufs,
            tx_bufs,
            rx_tail: 0,
            tx_tail: 0,
        })
    }

    pub fn mac(&self) -> MacAddr {
        self.mac
    }

    pub fn name(&self) -> &'static str {
        "e1000"
    }

    pub fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if frame.len() > 1518 {
            return Err("e1000: frame too large");
        }
        let idx = self.tx_tail as usize % TX_DESC_COUNT;
        let buf = &mut self.tx_bufs[idx];
        buf.as_mut_slice()[..frame.len()].copy_from_slice(frame);

        let desc = unsafe { &mut *self.tx_descs.virt.as_mut_ptr::<TxDesc>().add(idx) };
        desc.addr = buf.phys.as_u64();
        desc.length = frame.len() as u16;
        desc.cmd = (1 << 0) | (1 << 1) | (1 << 3); // EOP | IFCS | RS
        desc.status = 0;

        self.tx_tail = self.tx_tail.wrapping_add(1);
        write_reg(self.mmio, REG_TDT, (self.tx_tail as usize % TX_DESC_COUNT) as u32);

        // Wait for DD
        for _ in 0..100_000 {
            if desc.status & 1 != 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("e1000: tx timeout")
    }

    pub fn recv<'a>(&mut self, out: &'a mut [u8]) -> Option<&'a [u8]> {
        let idx = self.rx_tail as usize % RX_DESC_COUNT;
        let desc = unsafe { &mut *self.rx_descs.virt.as_mut_ptr::<RxDesc>().add(idx) };
        if desc.status & 1 == 0 {
            return None;
        }
        let len = desc.length as usize;
        if len == 0 || len > out.len() || len > RX_BUF_SIZE {
            desc.status = 0;
            self.rx_tail = self.rx_tail.wrapping_add(1);
            write_reg(
                self.mmio,
                REG_RDT,
                (self.rx_tail as usize % RX_DESC_COUNT) as u32,
            );
            return None;
        }
        out[..len].copy_from_slice(&self.rx_bufs[idx].as_slice()[..len]);
        desc.status = 0;
        self.rx_tail = self.rx_tail.wrapping_add(1);
        write_reg(
            self.mmio,
            REG_RDT,
            (self.rx_tail as usize % RX_DESC_COUNT) as u32,
        );
        Some(&out[..len])
    }
}

fn read_reg(mmio: usize, offset: usize) -> u32 {
    unsafe { read_volatile((mmio + offset) as *const u32) }
}

fn write_reg(mmio: usize, offset: usize, value: u32) {
    unsafe { write_volatile((mmio + offset) as *mut u32, value) }
}

fn read_mac(mmio: usize) -> MacAddr {
    // Try EEPROM first
    let mut mac = [0u8; 6];
    for i in 0..3 {
        write_reg(mmio, REG_EERD, ((i as u32) << 8) | 1);
        for _ in 0..1000 {
            let v = read_reg(mmio, REG_EERD);
            if v & (1 << 4) != 0 {
                let word = (v >> 16) as u16;
                mac[i * 2] = (word & 0xFF) as u8;
                mac[i * 2 + 1] = (word >> 8) as u8;
                break;
            }
        }
    }
    if mac.iter().any(|&b| b != 0) {
        return MacAddr(mac);
    }
    // Fallback RAL
    let low = read_reg(mmio, REG_RAL);
    let high = read_reg(mmio, REG_RAH);
    MacAddr([
        (low & 0xFF) as u8,
        ((low >> 8) & 0xFF) as u8,
        ((low >> 16) & 0xFF) as u8,
        ((low >> 24) & 0xFF) as u8,
        (high & 0xFF) as u8,
        ((high >> 8) & 0xFF) as u8,
    ])
}

#[allow(dead_code)]
fn _log_status(mmio: usize) {
    println!("e1000 status {:#x}", read_reg(mmio, REG_STATUS));
}
