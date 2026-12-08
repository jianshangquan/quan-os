//! Virtio-net over PCI (modern + transitional), polling mode.

use core::ptr::{read_volatile, write_volatile};

use crate::bus::{self as pci, PciDevice};
use crate::mem::dma::{self, DmaBuffer};

use super::ethernet::MacAddr;

const VIRTIO_PCI_CAP_COMMON_CFG: u8 = 1;
const VIRTIO_PCI_CAP_NOTIFY_CFG: u8 = 2;
const VIRTIO_PCI_CAP_ISR_CFG: u8 = 3;
const VIRTIO_PCI_CAP_DEVICE_CFG: u8 = 4;

const VIRTIO_STATUS_ACK: u8 = 1;
const VIRTIO_STATUS_DRIVER: u8 = 2;
const VIRTIO_STATUS_DRIVER_OK: u8 = 4;
const VIRTIO_STATUS_FEATURES_OK: u8 = 8;
const VIRTIO_STATUS_FAILED: u8 = 128;

const VIRTIO_NET_F_MAC: u32 = 5;
const VIRTQ_DESC_F_NEXT: u16 = 1;
const VIRTQ_DESC_F_WRITE: u16 = 2;

const QUEUE_SIZE: u16 = 8;
const RX_Q: u16 = 0;
const TX_Q: u16 = 1;

#[repr(C)]
struct VirtqDesc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct VirtqAvail {
    flags: u16,
    idx: u16,
    ring: [u16; QUEUE_SIZE as usize],
    used_event: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VirtqUsedElem {
    id: u32,
    len: u32,
}

#[repr(C)]
struct VirtqUsed {
    flags: u16,
    idx: u16,
    ring: [VirtqUsedElem; QUEUE_SIZE as usize],
    avail_event: u16,
}

/// Legacy/basic virtio-net header (no `num_buffers` — that field exists only with MRG_RXBUF).
#[repr(C)]
struct VirtioNetHdr {
    flags: u8,
    gso_type: u8,
    hdr_len: u16,
    gso_size: u16,
    csum_start: u16,
    csum_offset: u16,
}

struct Queue {
    index: u16,
    size: u16,
    desc: DmaBuffer,
    avail: DmaBuffer,
    used: DmaBuffer,
    last_used: u16,
    notify_off: u16,
}

pub struct VirtioNet {
    common: usize,
    notify: usize,
    notify_mul: u32,
    device_cfg: usize,
    mac: MacAddr,
    rx: Queue,
    tx: Queue,
    rx_bufs: [DmaBuffer; QUEUE_SIZE as usize],
    tx_bufs: [DmaBuffer; QUEUE_SIZE as usize],
    tx_free: u16,
}

pub fn probe() -> Option<PciDevice> {
    pci::devices().into_iter().find(|d| {
        d.vendor_id == pci::VENDOR_VIRTIO
            && (d.device_id == pci::VIRTIO_NET_MODERN
                || d.device_id == pci::VIRTIO_NET_TRANSITIONAL
                || d.device_id == 0x1000) // transitional net
    })
}

impl VirtioNet {
    pub fn init(dev: PciDevice) -> Result<Self, &'static str> {
        pci::enable_bus_master_mmio(dev.addr);

        let caps = read_capabilities(dev)?;
        let common = caps.common.ok_or("virtio: no common cfg")?;
        let notify = caps.notify.ok_or("virtio: no notify cfg")?;
        let device_cfg = caps.device_cfg.ok_or("virtio: no device cfg")?;
        let notify_mul = caps.notify_mul;

        // Reset
        write8(common + 0x14, 0); // device_status
        write8(common + 0x14, VIRTIO_STATUS_ACK);
        write8(common + 0x14, VIRTIO_STATUS_ACK | VIRTIO_STATUS_DRIVER);

        // Negotiate features: only MAC
        write32(common + 0x08, 0); // device_feature_select = 0
        let features = read32(common + 0x04);
        let mut negotiated = 0u32;
        if features & (1 << VIRTIO_NET_F_MAC) != 0 {
            negotiated |= 1 << VIRTIO_NET_F_MAC;
        }
        write32(common + 0x10, 0); // driver_feature_select
        write32(common + 0x0C, negotiated);
        write8(
            common + 0x14,
            VIRTIO_STATUS_ACK | VIRTIO_STATUS_DRIVER | VIRTIO_STATUS_FEATURES_OK,
        );
        if read8(common + 0x14) & VIRTIO_STATUS_FEATURES_OK == 0 {
            write8(common + 0x14, VIRTIO_STATUS_FAILED);
            return Err("virtio: FEATURES_OK rejected");
        }

        let mut mac = [0u8; 6];
        for i in 0..6 {
            mac[i] = read8(device_cfg + i);
        }

        let mut rx_bufs: [DmaBuffer; QUEUE_SIZE as usize] = unsafe { core::mem::zeroed() };
        let mut tx_bufs: [DmaBuffer; QUEUE_SIZE as usize] = unsafe { core::mem::zeroed() };
        for i in 0..QUEUE_SIZE as usize {
            rx_bufs[i] = dma::alloc_pages(1).ok_or("virtio: rx buf")?;
            tx_bufs[i] = dma::alloc_pages(1).ok_or("virtio: tx buf")?;
        }

        let rx = setup_queue(common, notify_mul, RX_Q)?;
        let tx = setup_queue(common, notify_mul, TX_Q)?;

        // Prime RX buffers: each packet needs hdr + data descriptors
        let mut rxq = rx;
        for i in 0..QUEUE_SIZE {
            offer_rx(&mut rxq, &rx_bufs[i as usize], i);
        }
        notify_queue(notify, notify_mul, &rxq);

        write8(
            common + 0x14,
            VIRTIO_STATUS_ACK
                | VIRTIO_STATUS_DRIVER
                | VIRTIO_STATUS_FEATURES_OK
                | VIRTIO_STATUS_DRIVER_OK,
        );

        Ok(Self {
            common,
            notify,
            notify_mul,
            device_cfg,
            mac: MacAddr(mac),
            rx: rxq,
            tx,
            rx_bufs,
            tx_bufs,
            tx_free: 0,
        })
    }

    pub fn mac(&self) -> MacAddr {
        self.mac
    }

    pub fn name(&self) -> &'static str {
        "virtio-net"
    }

    pub fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if frame.len() > 1514 {
            return Err("virtio: frame too large");
        }
        let idx = (self.tx_free % QUEUE_SIZE) as usize;
        let buf = &mut self.tx_bufs[idx];

        // Layout: virtio_net_hdr + ethernet frame
        let hdr_len = core::mem::size_of::<VirtioNetHdr>();
        buf.zero();
        let slice = buf.as_mut_slice();
        // hdr already zeroed
        slice[hdr_len..hdr_len + frame.len()].copy_from_slice(frame);
        let total = hdr_len + frame.len();

        let desc = unsafe { &mut *self.tx.desc.virt.as_mut_ptr::<VirtqDesc>().add(idx) };
        desc.addr = buf.phys.as_u64();
        desc.len = total as u32;
        desc.flags = 0;
        desc.next = 0;

        let avail = unsafe { &mut *self.tx.avail.virt.as_mut_ptr::<VirtqAvail>() };
        let aidx = avail.idx as usize % QUEUE_SIZE as usize;
        avail.ring[aidx] = idx as u16;
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        avail.idx = avail.idx.wrapping_add(1);
        notify_queue(self.notify, self.notify_mul, &self.tx);

        // Wait used
        let used = unsafe { &*self.tx.used.virt.as_ptr::<VirtqUsed>() };
        for _ in 0..100_000 {
            if used.idx != self.tx.last_used {
                self.tx.last_used = used.idx;
                self.tx_free = self.tx_free.wrapping_add(1);
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("virtio: tx timeout")
    }

    pub fn recv<'a>(&mut self, out: &'a mut [u8]) -> Option<&'a [u8]> {
        let used = unsafe { &*self.rx.used.virt.as_ptr::<VirtqUsed>() };
        if used.idx == self.rx.last_used {
            return None;
        }
        let uidx = self.rx.last_used as usize % QUEUE_SIZE as usize;
        let elem = used.ring[uidx];
        self.rx.last_used = self.rx.last_used.wrapping_add(1);

        let desc_idx = elem.id as usize % QUEUE_SIZE as usize;
        let hdr_len = core::mem::size_of::<VirtioNetHdr>();
        let total = elem.len as usize;
        if total <= hdr_len {
            offer_rx(&mut self.rx, &self.rx_bufs[desc_idx], desc_idx as u16);
            notify_queue(self.notify, self.notify_mul, &self.rx);
            return None;
        }
        let payload_len = total - hdr_len;
        if payload_len > out.len() {
            offer_rx(&mut self.rx, &self.rx_bufs[desc_idx], desc_idx as u16);
            notify_queue(self.notify, self.notify_mul, &self.rx);
            return None;
        }
        out[..payload_len]
            .copy_from_slice(&self.rx_bufs[desc_idx].as_slice()[hdr_len..hdr_len + payload_len]);

        offer_rx(&mut self.rx, &self.rx_bufs[desc_idx], desc_idx as u16);
        notify_queue(self.notify, self.notify_mul, &self.rx);
        Some(&out[..payload_len])
    }
}

struct Caps {
    common: Option<usize>,
    notify: Option<usize>,
    notify_mul: u32,
    device_cfg: Option<usize>,
    #[allow(dead_code)]
    isr: Option<usize>,
}

fn read_capabilities(dev: PciDevice) -> Result<Caps, &'static str> {
    let status = pci::read_u16(dev.addr, 0x06);
    if status & (1 << 4) == 0 {
        return Err("virtio: no capability list");
    }
    let mut ptr = pci::read_u8(dev.addr, 0x34);
    let mut caps = Caps {
        common: None,
        notify: None,
        notify_mul: 1,
        device_cfg: None,
        isr: None,
    };
    let mut guard = 0;
    while ptr != 0 && guard < 64 {
        guard += 1;
        let id = pci::read_u8(dev.addr, ptr);
        let next = pci::read_u8(dev.addr, ptr + 1);
        if id == 0x09 {
            // vendor-specific virtio
            let cfg_type = pci::read_u8(dev.addr, ptr + 3);
            let bar = pci::read_u8(dev.addr, ptr + 4);
            let off = pci::read_u32(dev.addr, ptr + 8);
            let (bar_phys, is_io, _) = pci::read_bar(dev.addr, bar).ok_or("virtio: bad BAR")?;
            if is_io {
                ptr = next;
                continue;
            }
            let base = dma::phys_to_virt(bar_phys).as_u64() as usize + off as usize;
            match cfg_type {
                VIRTIO_PCI_CAP_COMMON_CFG => caps.common = Some(base),
                VIRTIO_PCI_CAP_NOTIFY_CFG => {
                    caps.notify = Some(base);
                    caps.notify_mul = pci::read_u32(dev.addr, ptr + 16);
                }
                VIRTIO_PCI_CAP_ISR_CFG => caps.isr = Some(base),
                VIRTIO_PCI_CAP_DEVICE_CFG => caps.device_cfg = Some(base),
                _ => {}
            }
        }
        ptr = next;
    }
    Ok(caps)
}

fn setup_queue(common: usize, _notify_mul: u32, qidx: u16) -> Result<Queue, &'static str> {
    write16(common + 0x16, qidx); // queue_select
    let size = read16(common + 0x18).min(QUEUE_SIZE);
    if size == 0 {
        return Err("virtio: queue size 0");
    }
    write16(common + 0x18, size);

    let desc = dma::alloc_zeroed(core::mem::size_of::<VirtqDesc>() * size as usize)
        .ok_or("virtio: desc")?;
    let avail = dma::alloc_zeroed(64).ok_or("virtio: avail")?;
    let used = dma::alloc_zeroed(64).ok_or("virtio: used")?;

    write64(common + 0x20, desc.phys.as_u64()); // queue_desc
    write64(common + 0x28, avail.phys.as_u64()); // queue_driver
    write64(common + 0x30, used.phys.as_u64()); // queue_device
    write16(common + 0x1C, 1); // queue_enable
    let notify_off = read16(common + 0x1E); // queue_notify_off
    Ok(Queue {
        index: qidx,
        size,
        desc,
        avail,
        used,
        last_used: 0,
        notify_off,
    })
}

fn offer_rx(q: &mut Queue, buf: &DmaBuffer, idx: u16) {
    let desc = unsafe { &mut *q.desc.virt.as_mut_ptr::<VirtqDesc>().add(idx as usize) };
    desc.addr = buf.phys.as_u64();
    desc.len = 1526; // hdr + mtu
    desc.flags = VIRTQ_DESC_F_WRITE;
    desc.next = 0;

    let avail = unsafe { &mut *q.avail.virt.as_mut_ptr::<VirtqAvail>() };
    let aidx = avail.idx as usize % q.size as usize;
    avail.ring[aidx] = idx;
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    avail.idx = avail.idx.wrapping_add(1);
}

fn notify_queue(notify_base: usize, mul: u32, q: &Queue) {
    let addr = notify_base + (q.notify_off as usize * mul as usize);
    write16(addr, q.index);
}

fn read8(addr: usize) -> u8 {
    unsafe { read_volatile(addr as *const u8) }
}
fn write8(addr: usize, v: u8) {
    unsafe { write_volatile(addr as *mut u8, v) }
}
fn read16(addr: usize) -> u16 {
    unsafe { read_volatile(addr as *const u16) }
}
fn write16(addr: usize, v: u16) {
    unsafe { write_volatile(addr as *mut u16, v) }
}
fn read32(addr: usize) -> u32 {
    unsafe { read_volatile(addr as *const u32) }
}
fn write32(addr: usize, v: u32) {
    unsafe { write_volatile(addr as *mut u32, v) }
}
fn write64(addr: usize, v: u64) {
    unsafe { write_volatile(addr as *mut u64, v) }
}
