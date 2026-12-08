//! Legacy i8042 PS/2 controller: enable + poll (UTM often needs both).

use x86_64::instructions::port::Port;

fn status() -> u8 {
    unsafe { Port::<u8>::new(0x64).read() }
}

fn read_data() -> u8 {
    unsafe { Port::<u8>::new(0x60).read() }
}

fn write_cmd(cmd: u8) {
    wait_input_clear();
    unsafe { Port::<u8>::new(0x64).write(cmd) };
}

fn write_data(data: u8) {
    wait_input_clear();
    unsafe { Port::<u8>::new(0x60).write(data) };
}

fn wait_input_clear() {
    for _ in 0..100_000 {
        if status() & 0x02 == 0 {
            return;
        }
    }
}

fn wait_output_full() -> bool {
    for _ in 0..100_000 {
        if status() & 0x01 != 0 {
            return true;
        }
    }
    false
}

fn flush_output() {
    for _ in 0..64 {
        if status() & 0x01 == 0 {
            break;
        }
        let _ = read_data();
    }
}

/// Enable keyboard interface + IRQ1; keep init minimal so UTM/QEMU i8042 stays happy.
pub fn init() {
    flush_output();

    write_cmd(0x20); // read controller config
    let mut cfg = if wait_output_full() {
        read_data()
    } else {
        0x41 // IRQ1 + translation defaults
    };
    // Enable keyboard IRQ (bit0) + scancode translation (bit6); keep keyboard clock on.
    cfg |= 0x01 | 0x40;
    cfg &= !0x10; // clear disable-keyboard
    cfg &= !0x02; // mouse IRQ off
    write_cmd(0x60);
    write_data(cfg);

    write_cmd(0xAE); // enable keyboard interface
    flush_output();
}

/// Drain any scancodes sitting in the controller (works even if IRQ1 never fires).
pub fn poll_scancodes(push: impl FnMut(u8)) {
    let mut push = push;
    for _ in 0..32 {
        if status() & 0x01 == 0 {
            break;
        }
        // Only keyboard data (bit5 = mouse).
        let st = status();
        let sc = read_data();
        if st & 0x20 == 0 {
            push(sc);
        }
    }
}
