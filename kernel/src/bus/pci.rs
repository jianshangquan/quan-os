//! PCI configuration space access and bus scan (ports 0xCF8 / 0xCFC).

use alloc::vec::Vec;
use spin::Mutex;
use x86_64::instructions::port::Port;
use x86_64::PhysAddr;

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

pub const VENDOR_VIRTIO: u16 = 0x1AF4;
pub const VENDOR_INTEL: u16 = 0x8086;
pub const DEVICE_E1000: u16 = 0x100E; // 82540EM
pub const DEVICE_E1000_82545: u16 = 0x100F;

/// Virtio modern network device ID (transitional is 0x1000).
pub const VIRTIO_NET_MODERN: u16 = 0x1041;
pub const VIRTIO_NET_TRANSITIONAL: u16 = 0x1000;

pub const CLASS_SERIAL_BUS: u8 = 0x0C;
pub const SUBCLASS_USB: u8 = 0x03;
pub const PROG_IF_XHCI: u8 = 0x30;

pub const CLASS_MASS_STORAGE: u8 = 0x01;
pub const SUBCLASS_IDE: u8 = 0x01;
pub const SUBCLASS_SATA: u8 = 0x06; // often AHCI
pub const SUBCLASS_OTHER: u8 = 0x80;

/// True when the host bridge looks like Q35 (not legacy i440FX `8086:1237`).
pub fn is_q35_host() -> bool {
    devices().iter().any(|d| {
        d.addr.bus == 0
            && d.addr.device == 0
            && d.addr.function == 0
            && d.vendor_id == VENDOR_INTEL
            && d.device_id != 0x1237
    })
}

pub fn has_ide_controller() -> bool {
    devices()
        .iter()
        .any(|d| d.class == CLASS_MASS_STORAGE && d.subclass == SUBCLASS_IDE)
}

pub fn has_ahci_or_sata() -> bool {
    devices()
        .iter()
        .any(|d| d.class == CLASS_MASS_STORAGE && d.subclass == SUBCLASS_SATA)
}

pub fn has_virtio_blk() -> bool {
    devices()
        .iter()
        .any(|d| d.vendor_id == VENDOR_VIRTIO && matches!(d.device_id, 0x1001 | 0x1042))
}

#[derive(Clone, Copy, Debug)]
pub struct PciAddress {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl PciAddress {
    pub fn new(bus: u8, device: u8, function: u8) -> Self {
        Self {
            bus,
            device,
            function,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PciDevice {
    pub addr: PciAddress,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub revision: u8,
    pub interrupt_line: u8,
    pub header_type: u8,
}

static DEVICES: Mutex<Vec<PciDevice>> = Mutex::new(Vec::new());

fn config_addr(addr: PciAddress, offset: u8) -> u32 {
    let offset = offset & 0xFC;
    0x8000_0000
        | ((addr.bus as u32) << 16)
        | ((addr.device as u32) << 11)
        | ((addr.function as u32) << 8)
        | (offset as u32)
}

pub fn read_u32(addr: PciAddress, offset: u8) -> u32 {
    unsafe {
        let mut cfg: Port<u32> = Port::new(CONFIG_ADDRESS);
        let mut data: Port<u32> = Port::new(CONFIG_DATA);
        cfg.write(config_addr(addr, offset));
        data.read()
    }
}

pub fn write_u32(addr: PciAddress, offset: u8, value: u32) {
    unsafe {
        let mut cfg: Port<u32> = Port::new(CONFIG_ADDRESS);
        let mut data: Port<u32> = Port::new(CONFIG_DATA);
        cfg.write(config_addr(addr, offset));
        data.write(value);
    }
}

pub fn read_u16(addr: PciAddress, offset: u8) -> u16 {
    let val = read_u32(addr, offset & 0xFC);
    let shift = (offset & 2) * 8;
    ((val >> shift) & 0xFFFF) as u16
}

pub fn read_u8(addr: PciAddress, offset: u8) -> u8 {
    let val = read_u32(addr, offset & 0xFC);
    let shift = (offset & 3) * 8;
    ((val >> shift) & 0xFF) as u8
}

pub fn write_u16(addr: PciAddress, offset: u8, value: u16) {
    let aligned = offset & 0xFC;
    let shift = (offset & 2) * 8;
    let mut cur = read_u32(addr, aligned);
    cur &= !(0xFFFF << shift);
    cur |= (value as u32) << shift;
    write_u32(addr, aligned, cur);
}

pub fn enable_bus_master_mmio(addr: PciAddress) {
    let mut command = read_u16(addr, 0x04);
    command |= 1 << 1 | 1 << 2; // memory space + bus master
    write_u16(addr, 0x04, command);
}

/// Read a 32-bit BAR and return (phys_addr, size_hint_is_io, is_64bit).
pub fn read_bar(addr: PciAddress, bar_index: u8) -> Option<(PhysAddr, bool, bool)> {
    let offset = 0x10 + bar_index * 4;
    let bar = read_u32(addr, offset);
    if bar == 0 || bar == 0xFFFF_FFFF {
        return None;
    }
    let is_io = (bar & 1) != 0;
    if is_io {
        let port = (bar & !0b11) as u64;
        return Some((PhysAddr::new(port), true, false));
    }
    let is_64 = ((bar >> 1) & 0b11) == 0b10;
    let mut addr64 = (bar & 0xFFFF_FFF0) as u64;
    if is_64 {
        let high = read_u32(addr, offset + 4) as u64;
        addr64 |= high << 32;
    }
    Some((PhysAddr::new(addr64), false, is_64))
}

/// Probe BAR size by writing all-ones (caller should only do this during init).
pub fn bar_size(addr: PciAddress, bar_index: u8) -> u64 {
    let offset = 0x10 + bar_index * 4;
    let original = read_u32(addr, offset);
    write_u32(addr, offset, 0xFFFF_FFFF);
    let size_bar = read_u32(addr, offset);
    write_u32(addr, offset, original);
    if (original & 1) != 0 {
        let size = !(size_bar & !0b11) + 1;
        return size as u64;
    }
    let size = !(size_bar & 0xFFFF_FFF0) + 1;
    size as u64
}

fn read_device(addr: PciAddress) -> Option<PciDevice> {
    let vendor_device = read_u32(addr, 0x00);
    let vendor_id = (vendor_device & 0xFFFF) as u16;
    if vendor_id == 0xFFFF {
        return None;
    }
    let device_id = ((vendor_device >> 16) & 0xFFFF) as u16;
    let class_reg = read_u32(addr, 0x08);
    let revision = (class_reg & 0xFF) as u8;
    let prog_if = ((class_reg >> 8) & 0xFF) as u8;
    let subclass = ((class_reg >> 16) & 0xFF) as u8;
    let class = ((class_reg >> 24) & 0xFF) as u8;
    let header = read_u8(addr, 0x0E);
    let interrupt_line = read_u8(addr, 0x3C);
    Some(PciDevice {
        addr,
        vendor_id,
        device_id,
        class,
        subclass,
        prog_if,
        revision,
        interrupt_line,
        header_type: header & 0x7F,
    })
}

pub fn init() {
    let mut list = Vec::new();
    // Scan the first 16 buses (covers QEMU/UTM and typical desktop chipsets).
    for bus in 0u8..16 {
        for device in 0u8..32 {
            let addr0 = PciAddress::new(bus, device, 0);
            let Some(dev) = read_device(addr0) else {
                continue;
            };
            let multifunction = (read_u8(addr0, 0x0E) & 0x80) != 0;
            list.push(dev);
            if multifunction {
                for function in 1u8..8 {
                    let addr = PciAddress::new(bus, device, function);
                    if let Some(dev) = read_device(addr) {
                        list.push(dev);
                    }
                }
            }
        }
    }
    *DEVICES.lock() = list;
}

pub fn devices() -> Vec<PciDevice> {
    DEVICES.lock().clone()
}

pub fn find_by_vendor_device(vendor: u16, device: u16) -> Option<PciDevice> {
    DEVICES
        .lock()
        .iter()
        .copied()
        .find(|d| d.vendor_id == vendor && d.device_id == device)
}

pub fn find_by_class(class: u8, subclass: u8, prog_if: Option<u8>) -> Option<PciDevice> {
    DEVICES.lock().iter().copied().find(|d| {
        d.class == class
            && d.subclass == subclass
            && prog_if.map(|p| d.prog_if == p).unwrap_or(true)
    })
}

pub fn print_devices() {
    let list = devices();
    crate::println!("PCI devices ({}):", list.len());
    for d in list.iter() {
        crate::println!(
            "  {:02x}:{:02x}.{} {:04x}:{:04x} class {:02x}:{:02x}:{:02x}",
            d.addr.bus,
            d.addr.device,
            d.addr.function,
            d.vendor_id,
            d.device_id,
            d.class,
            d.subclass,
            d.prog_if
        );
    }
}

/// Map every MMIO BAR into the Limine HHDM (RAM-only HHDM misses PCI holes).
pub fn map_mmio_bars(
    mapper: &mut x86_64::structures::paging::OffsetPageTable<'_>,
    frame_allocator: &mut impl x86_64::structures::paging::FrameAllocator<
        x86_64::structures::paging::Size4KiB,
    >,
    phys_offset: x86_64::VirtAddr,
) {
    let list = devices();
    let mut mapped = 0u32;
    for d in list {
        let mut bar_i = 0u8;
        while bar_i < 6 {
            let Some((phys, is_io, is_64)) = read_bar(d.addr, bar_i) else {
                bar_i += 1;
                continue;
            };
            if is_io {
                bar_i += 1;
                continue;
            }
            let mut size = bar_size(d.addr, bar_i);
            if size == 0 || size > 256 * 1024 * 1024 {
                size = 0x1000;
            }
            // Round up to page; map at least one page.
            size = (size + 0xfff) & !0xfff;
            let start = phys.as_u64() & !0xfff;
            if crate::mem::map_physical_range(
                mapper,
                frame_allocator,
                phys_offset,
                start,
                start + size,
            )
            .is_ok()
            {
                mapped += 1;
            }
            bar_i += if is_64 { 2 } else { 1 };
        }
    }
    crate::println!("[ok] mapped {mapped} PCI MMIO BAR(s)");
}
