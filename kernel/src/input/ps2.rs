//! Legacy i8042 PS/2 controller helpers.

use x86_64::instructions::port::Port;

fn status() -> u8 {
    unsafe { Port::<u8>::new(0x64).read() }
}

fn read_data() -> u8 {
    unsafe { Port::<u8>::new(0x60).read() }
}

/// Do not reconfigure the controller — QEMU/UTM Force-PS/2 is already set up by
/// firmware. Aggressive 8042 command sequences have left UTM with a dead keyboard.
pub fn init() {
    // Drain leftover bytes only.
    for _ in 0..64 {
        if status() & 0x01 == 0 {
            break;
        }
        let _ = read_data();
    }
}

/// Drain any scancodes sitting in the controller (works even if IRQ1 never fires).
pub fn poll_scancodes(mut push: impl FnMut(u8)) {
    for _ in 0..32 {
        if status() & 0x01 == 0 {
            break;
        }
        push(read_data());
    }
}
