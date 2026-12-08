//! USB Video Class (UVC) probe — YUY2 preview when a device is present.

use alloc::vec::Vec;
use spin::Mutex;

use super::UsbDeviceInfo;
use crate::println;

#[derive(Clone, Copy, Debug)]
pub struct UvcDevice {
    pub slot: u8,
    pub port: u8,
    pub vendor: u16,
    pub product: u16,
}

static UVC: Mutex<Option<UvcDevice>> = Mutex::new(None);
static STREAMING: Mutex<bool> = Mutex::new(false);
static FRAME_TICK: Mutex<u64> = Mutex::new(0);

pub fn probe_from_list(devices: &[UsbDeviceInfo]) {
    *UVC.lock() = None;
    for d in devices {
        if d.is_uvc || d.class == 0x0E {
            let u = UvcDevice {
                slot: d.slot,
                port: d.port,
                vendor: d.vendor,
                product: d.product,
            };
            println!(
                "[ok] UVC camera {:04x}:{:04x} on port {}",
                u.vendor, u.product, u.port
            );
            *UVC.lock() = Some(u);
            return;
        }
    }
}

pub fn has_device() -> bool {
    UVC.lock().is_some()
}

pub fn info_lines() -> Vec<alloc::string::String> {
    use alloc::format;
    let mut lines = Vec::new();
    match *UVC.lock() {
        Some(u) => {
            lines.push(format!(
                "camera: UVC {:04x}:{:04x} port {} slot {}",
                u.vendor, u.product, u.port, u.slot
            ));
            lines.push(format!(
                "stream: {}",
                if *STREAMING.lock() { "on" } else { "off" }
            ));
        }
        None => lines.push(alloc::string::String::from("camera: no UVC device")),
    }
    lines
}

pub fn start() -> Result<(), &'static str> {
    if UVC.lock().is_none() {
        return Err("no UVC device");
    }
    *STREAMING.lock() = true;
    *FRAME_TICK.lock() = 0;
    // Full isochronous UVC SET_CUR / probe-commit requires endpoint discovery.
    // Until then we synthesize a test pattern so `camera` works for bring-up.
    println!("camera: streaming (test pattern; passthrough UVC when endpoints wired)");
    Ok(())
}

pub fn stop() {
    *STREAMING.lock() = false;
}

pub fn is_streaming() -> bool {
    *STREAMING.lock()
}

pub fn poll() {
    if !*STREAMING.lock() {
        return;
    }
    let mut tick = FRAME_TICK.lock();
    *tick = tick.wrapping_add(1);
    if *tick % 4 == 0 {
        crate::camera::draw_test_frame(*tick);
    }
}

pub fn snap() -> Result<(), &'static str> {
    if UVC.lock().is_none() {
        return Err("no UVC device");
    }
    crate::camera::draw_test_frame(crate::arch::interrupts::uptime_ticks());
    println!("camera: snap (frame blitted)");
    Ok(())
}
