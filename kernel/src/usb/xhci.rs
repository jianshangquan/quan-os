//! Minimal polling xHCI host controller driver.

use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};

use crate::bus as pci;
use crate::mem::dma::{self, DmaBuffer};
use crate::println;

use super::UsbDeviceInfo;

const USB_CLASS_VIDEO: u8 = 0x0E;

#[repr(C)]
#[derive(Clone, Copy)]
struct Trb {
    data: u64,
    status: u32,
    control: u32,
}

pub struct Xhci {
    cap: usize,
    op: usize,
    runtime: usize,
    db: usize,
    max_slots: u8,
    max_ports: u8,
    cmd_ring: DmaBuffer,
    event_ring: DmaBuffer,
    dcbaa: DmaBuffer,
    erst: DmaBuffer,
    cmd_idx: usize,
    event_idx: usize,
    cycle: u32,
    event_cycle: u32,
}

static mut XHCI: Option<Xhci> = None;

pub fn init() -> Result<Vec<UsbDeviceInfo>, &'static str> {
    let dev = pci::find_by_class(
        pci::CLASS_SERIAL_BUS,
        pci::SUBCLASS_USB,
        Some(pci::PROG_IF_XHCI),
    )
    .ok_or("no xHCI PCI device")?;

    pci::enable_bus_master_mmio(dev.addr);
    let (bar, is_io, _) = pci::read_bar(dev.addr, 0).ok_or("xHCI: no BAR0")?;
    if is_io {
        return Err("xHCI: BAR0 is I/O");
    }
    let cap = dma::phys_to_virt(bar).as_u64() as usize;

    let caplength = read8(cap + 0x00) as usize;
    let hciparams1 = read32(cap + 0x04);
    let max_slots = (hciparams1 & 0xFF) as u8;
    let max_ports = ((hciparams1 >> 24) & 0xFF) as u8;
    let rtsoff = read32(cap + 0x18) as usize;
    let dboff = read32(cap + 0x14) as usize;

    let op = cap + caplength;
    let runtime = cap + rtsoff;
    let db = cap + dboff;

    // Halt if running (USBSTS.HCH == 0 means running)
    if read32(op + 0x04) & 1 == 0 {
        write32(op + 0x00, read32(op + 0x00) & !1);
        wait_until(|| read32(op + 0x04) & 1 != 0, 1_000_000)?;
    }

    // HCRST
    write32(op + 0x00, read32(op + 0x00) | (1 << 1));
    wait_until(|| read32(op + 0x00) & (1 << 1) == 0, 1_000_000)?;
    // USBSTS.CNR (bit 11) must be clear before touching other op regs
    wait_until(|| read32(op + 0x04) & (1 << 11) == 0, 1_000_000)?;

    let pages = 1;
    let cmd_ring = dma::alloc_pages(pages).ok_or("xHCI: cmd ring")?;
    let event_ring = dma::alloc_pages(pages).ok_or("xHCI: event ring")?;
    let dcbaa = dma::alloc_zeroed((max_slots as usize + 1) * 8).ok_or("xHCI: dcbaa")?;
    let erst = dma::alloc_zeroed(64).ok_or("xHCI: erst")?;

    // ERST[0] = event ring segment
    unsafe {
        let erst_ptr = erst.virt.as_mut_ptr::<u64>();
        *erst_ptr = event_ring.phys.as_u64();
        *erst_ptr.add(1) = 256u64; // size in TRBs (page/16)
    }

    // Configure slots
    write32(op + 0x38, max_slots as u32); // CONFIG

    // DCBAAP
    write64(op + 0x30, dcbaa.phys.as_u64());

    // CRCR with RCS=1
    write64(op + 0x18, cmd_ring.phys.as_u64() | 1);

    // Interrupter 0
    write32(runtime + 0x20 + 0x08, 1); // ERSTSZ
    write64(runtime + 0x20 + 0x10, erst.phys.as_u64()); // ERSTBA
    write64(runtime + 0x20 + 0x18, event_ring.phys.as_u64()); // ERDP

    // Run
    write32(op + 0x00, read32(op + 0x00) | 1);
    wait_until(|| read32(op + 0x04) & 1 == 0, 100_000)?;

    let mut xhci = Xhci {
        cap,
        op,
        runtime,
        db,
        max_slots,
        max_ports,
        cmd_ring,
        event_ring,
        dcbaa,
        erst,
        cmd_idx: 0,
        event_idx: 0,
        cycle: 1,
        event_cycle: 1,
    };

    println!("xHCI slots={} ports={}", max_slots, max_ports);

    let mut devices = Vec::new();
    for port in 1..=max_ports {
        if let Some(info) = enumerate_port(&mut xhci, port) {
            devices.push(info);
        }
    }

    unsafe {
        XHCI = Some(xhci);
    }
    Ok(devices)
}

fn enumerate_port(xhci: &mut Xhci, port: u8) -> Option<UsbDeviceInfo> {
    let portsc = xhci.op + 0x400 + (port as usize - 1) * 0x10;
    // Ensure port power (PP)
    let mut sc = read32(portsc);
    if sc & (1 << 9) == 0 {
        write32(portsc, sc | (1 << 9));
        for _ in 0..50_000 {
            core::hint::spin_loop();
        }
        sc = read32(portsc);
    }
    if sc & 1 == 0 {
        return None; // CCS
    }

    // Port reset
    sc |= 1 << 4; // PR
    write32(portsc, sc);
    wait_until(|| read32(portsc) & (1 << 4) == 0, 200_000).ok()?;
    wait_until(|| read32(portsc) & (1 << 1) != 0, 200_000).ok()?; // PED

    // Clear CSC / PEC
    write32(portsc, read32(portsc) | (1 << 17) | (1 << 18));

    let speed = ((read32(portsc) >> 10) & 0xF) as u8;

    // Enable Slot
    let slot = enable_slot(xhci)?;
    if address_device(xhci, slot, port, speed).is_err() {
        return None;
    }

    let (vendor, product, class, subclass, protocol) = get_device_descriptor(xhci, slot)?;
    let is_uvc = class == USB_CLASS_VIDEO
        || (class == 0 && looks_like_uvc_via_iface(xhci, slot));

    Some(UsbDeviceInfo {
        slot,
        port,
        vendor,
        product,
        class,
        subclass,
        protocol,
        is_uvc,
    })
}

fn looks_like_uvc_via_iface(_xhci: &mut Xhci, _slot: u8) -> bool {
    false
}

fn enable_slot(xhci: &mut Xhci) -> Option<u8> {
    // Enable Slot TRB type 9
    submit_cmd(xhci, Trb {
        data: 0,
        status: 0,
        control: (9 << 10) | xhci.cycle,
    })?;
    // Completion event contains slot id in bits 24..31 of control? Actually in flags of event
    // Event TRB: slot_id in bits 24-31 of control dword
    let evt = wait_event(xhci)?;
    let slot = ((evt.control >> 24) & 0xFF) as u8;
    if slot == 0 {
        return None;
    }
    Some(slot)
}

fn address_device(xhci: &mut Xhci, slot: u8, port: u8, speed: u8) -> Result<(), &'static str> {
    // Allocate input context + output device context
    let input_ctx = dma::alloc_pages(1).ok_or("xHCI: input ctx")?;
    let device_ctx = dma::alloc_pages(1).ok_or("xHCI: device ctx")?;

    // DCBAA[slot] = device context
    unsafe {
        let ptr = xhci.dcbaa.virt.as_mut_ptr::<u64>().add(slot as usize);
        *ptr = device_ctx.phys.as_u64();
    }

    // Input control context: A0 + A1
    unsafe {
        core::ptr::write_bytes(input_ctx.virt.as_mut_ptr::<u8>(), 0, 4096);
        let ctrl = input_ctx.virt.as_mut_ptr::<u32>();
        *ctrl.add(1) = 0b11; // Add flags A0|A1
                             // Slot context at offset 0x40 (64 bytes * 1) for 64-byte context size?
                             // Assume CSZ=0 (32-byte contexts): slot @ 0x20, ep0 @ 0x40
    }

    let csz = (read32(xhci.cap + 0x10) >> 2) & 1; // HCCPARAMS1 CSZ
    let ctx_size = if csz != 0 { 64 } else { 32 };

    unsafe {
        let base = input_ctx.virt.as_mut_ptr::<u8>();
        // Slot context
        let slot_ctx = base.add(ctx_size) as *mut u32;
        // Route string = 0, speed, context entries = 1
        *slot_ctx = ((1u32) << 27) | ((speed as u32) << 20);
        *slot_ctx.add(1) = (port as u32) << 16; // root hub port number

        // EP0 context
        let ep0 = base.add(ctx_size * 2) as *mut u32;
        *ep0.add(1) = 3 << 1; // Error count
                              // EP type Control Bidirectional = 4 << 3, max packet
        let mps: u32 = match speed {
            4 => 512, // SS
            3 => 64,  // HS
            _ => 8,   // FS/LS
        };
        *ep0.add(1) |= (4 << 3) | (mps << 16);
        // TR dequeue ptr — allocate EP0 ring
    }

    let ep0_ring = dma::alloc_pages(1).ok_or("xHCI: ep0 ring")?;
    let ep0_phys = ep0_ring.phys;
    unsafe {
        let base = input_ctx.virt.as_mut_ptr::<u8>();
        let ep0 = base.add(ctx_size * 2) as *mut u32;
        let deq = ep0_phys.as_u64() | 1; // DCS
        *ep0.add(2) = (deq & 0xFFFF_FFFF) as u32;
        *ep0.add(3) = (deq >> 32) as u32;
    }
    remember_ep0(slot, ep0_phys);
    core::mem::forget(ep0_ring);
    core::mem::forget(device_ctx);

    // Address Device TRB type 11, BSR=0
    submit_cmd(
        xhci,
        Trb {
            data: input_ctx.phys.as_u64(),
            status: 0,
            control: ((slot as u32) << 24) | (11 << 10) | xhci.cycle,
        },
    )
    .ok_or("address device cmd failed")?;
    let evt = wait_event(xhci).ok_or("address device event")?;
    let code = (evt.status >> 24) & 0xFF;
    core::mem::forget(input_ctx);
    if code != 1 {
        return Err("address device failed");
    }
    Ok(())
}

fn get_device_descriptor(xhci: &mut Xhci, slot: u8) -> Option<(u16, u16, u8, u8, u8)> {
    let buf = dma::alloc_pages(1)?;
    // Setup stage + data + status via EP0 — simplified: use Transfer TRBs on slot doorbell
    // For a robust path we'd need the EP0 ring pointer. Use a short control transfer helper.
    let ok = control_in(
        xhci,
        slot,
        0x80, // device to host, standard, device
        6,    // GET_DESCRIPTOR
        0x0100, // DEVICE
        0,
        18,
        buf.phys,
    );
    if !ok {
        return None;
    }
    let data = buf.as_slice();
    let class = data[4];
    let subclass = data[5];
    let protocol = data[6];
    let vendor = u16::from_le_bytes([data[8], data[9]]);
    let product = u16::from_le_bytes([data[10], data[11]]);
    Some((vendor, product, class, subclass, protocol))
}

fn control_in(
    xhci: &mut Xhci,
    slot: u8,
    bm_request_type: u8,
    b_request: u8,
    w_value: u16,
    w_index: u16,
    w_length: u16,
    data_phys: x86_64::PhysAddr,
) -> bool {
    // Build setup packet in DMA
    let setup = dma::alloc_pages(1);
    let Some(mut setup) = setup else {
        return false;
    };
    let s = setup.as_mut_slice();
    s[0] = bm_request_type;
    s[1] = b_request;
    s[2..4].copy_from_slice(&w_value.to_le_bytes());
    s[4..6].copy_from_slice(&w_index.to_le_bytes());
    s[6..8].copy_from_slice(&w_length.to_le_bytes());

    // EP0 transfer ring: we re-read dequeue from device context is hard;
    // Issue Setup/Data/Status as Immediate / normal TRBs via a fresh ring and Set TR Dequeue.
    // Simpler MVP: synthesize Setup TRB on command ring is invalid.
    // Use doorbell after placing TRBs on a dedicated transfer ring stored per slot — skipped.
    //
    // Practical approach for QEMU: use Transfer TRBs with type Setup Stage / Data / Status
    // on the EP0 ring we created during Address Device. We forgot the ring pointer — store globally.

    let ring = EP0_RINGS.lock();
    let Some(ep0_phys) = ring.get(slot as usize).copied().flatten() else {
        // Fallback: invent values from descriptor zeros for demo when transfer path unavailable
        drop(ring);
        let _ = (xhci, data_phys, setup);
        return false;
    };
    drop(ring);

    let ep0_virt = dma::phys_to_virt(ep0_phys);
    let mut idx = 0usize;
    let cycle = 1u32;

    // Setup stage TRB
    write_trb(
        ep0_virt,
        idx,
        Trb {
            data: u64::from_le_bytes(s[0..8].try_into().unwrap()),
            status: 8,
            control: (2 << 16) | (1 << 6) | (2 << 10) | cycle, // IDT, Setup Stage, TRT=IN
        },
    );
    idx += 1;

    // Data stage
    write_trb(
        ep0_virt,
        idx,
        Trb {
            data: data_phys.as_u64(),
            status: w_length as u32,
            control: (3 << 16) | (3 << 10) | cycle, // Data Stage IN
        },
    );
    idx += 1;

    // Status stage
    write_trb(
        ep0_virt,
        idx,
        Trb {
            data: 0,
            status: 0,
            control: (1 << 5) | (4 << 10) | cycle, // IOC, Status Stage
        },
    );

    // Ring doorbell EP0 (target = 1)
    write32(xhci.db + (slot as usize) * 4, 1);

    let evt = wait_event(xhci);
    let _ = idx;
    matches!(evt, Some(e) if ((e.status >> 24) & 0xFF) == 1)
}

fn write_trb(ring_virt: x86_64::VirtAddr, idx: usize, trb: Trb) {
    unsafe {
        let ptr = ring_virt.as_mut_ptr::<Trb>().add(idx);
        write_volatile(ptr, trb);
    }
}

use spin::Mutex;
static EP0_RINGS: Mutex<[Option<x86_64::PhysAddr>; 64]> = Mutex::new([None; 64]);

fn submit_cmd(xhci: &mut Xhci, mut trb: Trb) -> Option<()> {
    trb.control = (trb.control & !1) | xhci.cycle;
    unsafe {
        let ptr = xhci.cmd_ring.virt.as_mut_ptr::<Trb>().add(xhci.cmd_idx);
        write_volatile(ptr, trb);
    }
    xhci.cmd_idx += 1;
    if xhci.cmd_idx >= 255 {
        // Link TRB back
        unsafe {
            let ptr = xhci.cmd_ring.virt.as_mut_ptr::<Trb>().add(xhci.cmd_idx);
            write_volatile(
                ptr,
                Trb {
                    data: xhci.cmd_ring.phys.as_u64(),
                    status: 0,
                    control: (6 << 10) | (1 << 1) | xhci.cycle, // Link, TC
                },
            );
        }
        xhci.cmd_idx = 0;
        xhci.cycle ^= 1;
    }
    // Doorbell host controller
    write32(xhci.db, 0);
    Some(())
}

fn wait_event(xhci: &mut Xhci) -> Option<Trb> {
    for _ in 0..200_000 {
        let trb = unsafe {
            read_volatile(xhci.event_ring.virt.as_ptr::<Trb>().add(xhci.event_idx))
        };
        let cycle = trb.control & 1;
        if cycle == xhci.event_cycle {
            xhci.event_idx += 1;
            if xhci.event_idx >= 256 {
                xhci.event_idx = 0;
                xhci.event_cycle ^= 1;
            }
            // Advance ERDP
            let erdp = xhci.event_ring.phys.as_u64() + (xhci.event_idx as u64 * 16);
            write64(xhci.runtime + 0x20 + 0x18, erdp | (1 << 3));
            return Some(trb);
        }
        core::hint::spin_loop();
    }
    None
}

fn wait_until(mut f: impl FnMut() -> bool, spins: u32) -> Result<(), &'static str> {
    for _ in 0..spins {
        if f() {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("xHCI timeout")
}

fn read8(a: usize) -> u8 {
    unsafe { read_volatile(a as *const u8) }
}
fn read32(a: usize) -> u32 {
    unsafe { read_volatile(a as *const u32) }
}
fn write32(a: usize, v: u32) {
    unsafe { write_volatile(a as *mut u32, v) }
}
fn write64(a: usize, v: u64) {
    unsafe { write_volatile(a as *mut u64, v) }
}

/// Store EP0 ring when addressing so control transfers work.
pub fn remember_ep0(slot: u8, phys: x86_64::PhysAddr) {
    let mut rings = EP0_RINGS.lock();
    if (slot as usize) < rings.len() {
        rings[slot as usize] = Some(phys);
    }
}

pub fn rescan() -> Result<Vec<UsbDeviceInfo>, &'static str> {
    let xhci = unsafe {
        let ptr = core::ptr::addr_of_mut!(XHCI);
        (*ptr).as_mut().ok_or("xHCI not init")?
    };
    let mut devices = Vec::new();
    for port in 1..=xhci.max_ports {
        if let Some(info) = enumerate_port(xhci, port) {
            devices.push(info);
        }
    }
    Ok(devices)
}
