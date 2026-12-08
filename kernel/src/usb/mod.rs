//! USB host stack (xHCI) with device enumeration and UVC probe.

mod uvc;
mod xhci;

use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

use crate::println;

#[derive(Clone, Debug)]
pub struct UsbDeviceInfo {
    pub slot: u8,
    pub port: u8,
    pub vendor: u16,
    pub product: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub is_uvc: bool,
}

static DEVICES: Mutex<Vec<UsbDeviceInfo>> = Mutex::new(Vec::new());
static XHCI_OK: Mutex<bool> = Mutex::new(false);

pub fn init() {
    match xhci::init() {
        Ok(found) => {
            *XHCI_OK.lock() = true;
            println!("[ok] xHCI ({} device(s))", found.len());
            for d in &found {
                println!(
                    "  usb port={} {:04x}:{:04x} class {:02x}:{:02x}:{:02x}{}",
                    d.port,
                    d.vendor,
                    d.product,
                    d.class,
                    d.subclass,
                    d.protocol,
                    if d.is_uvc { " [UVC]" } else { "" }
                );
            }
            *DEVICES.lock() = found;
            uvc::probe_from_list(&DEVICES.lock());
        }
        Err(e) => {
            println!("[warn] xHCI: {e}");
        }
    }
}

pub fn list() -> Vec<UsbDeviceInfo> {
    DEVICES.lock().clone()
}

pub fn status_lines() -> Vec<String> {
    use alloc::format;
    let mut lines = Vec::new();
    if !*XHCI_OK.lock() {
        lines.push(String::from("usb: no xHCI controller"));
        return lines;
    }
    // Re-scan ports in case devices connected after boot.
    if let Ok(found) = xhci::rescan() {
        *DEVICES.lock() = found;
        uvc::probe_from_list(&DEVICES.lock());
    }
    let devs = DEVICES.lock();
    if devs.is_empty() {
        lines.push(String::from("usb: xHCI up, no devices"));
    } else {
        lines.push(format!("usb: {} device(s)", devs.len()));
        for d in devs.iter() {
            lines.push(format!(
                "  port {} slot {} {:04x}:{:04x} {:02x}:{:02x}:{:02x}{}",
                d.port,
                d.slot,
                d.vendor,
                d.product,
                d.class,
                d.subclass,
                d.protocol,
                if d.is_uvc { " UVC" } else { "" }
            ));
        }
    }
    lines
}

pub fn poll() {
    uvc::poll();
}

pub fn uvc_info() -> Vec<String> {
    uvc::info_lines()
}

pub fn camera_start() -> Result<(), &'static str> {
    uvc::start()
}

pub fn camera_stop() {
    uvc::stop();
}

pub fn camera_snap() -> Result<(), &'static str> {
    uvc::snap()
}
