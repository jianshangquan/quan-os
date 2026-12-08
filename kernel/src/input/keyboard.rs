use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use pc_keyboard::{
    layouts, DecodedKey, HandleControl, KeyCode, KeyState, Keyboard, ScancodeSet1,
};
use spin::Mutex;

use crate::arch::interrupts;

const QUEUE_SIZE: usize = 128;
/// Wait this long after key-down before auto-repeat (~250 ms @ 100 Hz).
const REPEAT_DELAY_TICKS: u64 = 25;
/// Emit another key every this many ticks while held (~30 ms → ~33/sec).
const REPEAT_RATE_TICKS: u64 = 3;

const DECODED_QUEUE: usize = 32;

static HEAD: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
static BUFFER: Mutex<[u8; QUEUE_SIZE]> = Mutex::new([0; QUEUE_SIZE]);

static KEYBOARD: Mutex<Keyboard<layouts::Us104Key, ScancodeSet1>> = Mutex::new(Keyboard::new(
    ScancodeSet1::new(),
    layouts::Us104Key,
    // Ctrl+A/C/V/X → Unicode 0x01/0x03/0x16/0x18 for clipboard chords.
    HandleControl::MapLettersToUnicode,
));

static DECODED_HEAD: AtomicUsize = AtomicUsize::new(0);
static DECODED_TAIL: AtomicUsize = AtomicUsize::new(0);
static DECODED: Mutex<[DecodedKey; DECODED_QUEUE]> =
    Mutex::new([DecodedKey::Unicode('\0'); DECODED_QUEUE]);

static SHIFT_HELD: AtomicBool = AtomicBool::new(false);
static CTRL_HELD: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct HeldKey {
    code: KeyCode,
    key: DecodedKey,
    down_at: u64,
    last_emit: u64,
}

static HELD: Mutex<Option<HeldKey>> = Mutex::new(None);

pub fn push_scancode(scancode: u8) {
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % QUEUE_SIZE;
    if next == TAIL.load(Ordering::Relaxed) {
        return;
    }
    BUFFER.lock()[head] = scancode;
    HEAD.store(next, Ordering::Relaxed);
}

pub fn shift_held() -> bool {
    SHIFT_HELD.load(Ordering::Relaxed)
}

pub fn ctrl_held() -> bool {
    CTRL_HELD.load(Ordering::Relaxed)
}

/// True while a repeatable key is considered held (for tighter shell polling).
pub fn key_held() -> bool {
    HELD.lock().is_some()
}

fn pop_scancode() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Relaxed) {
        return None;
    }
    let scancode = BUFFER.lock()[tail];
    TAIL.store((tail + 1) % QUEUE_SIZE, Ordering::Relaxed);
    Some(scancode)
}

fn push_decoded(key: DecodedKey) {
    let head = DECODED_HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % DECODED_QUEUE;
    if next == DECODED_TAIL.load(Ordering::Relaxed) {
        return;
    }
    DECODED.lock()[head] = key;
    DECODED_HEAD.store(next, Ordering::Relaxed);
}

fn pop_decoded() -> Option<DecodedKey> {
    let tail = DECODED_TAIL.load(Ordering::Relaxed);
    if tail == DECODED_HEAD.load(Ordering::Relaxed) {
        return None;
    }
    let key = DECODED.lock()[tail];
    DECODED_TAIL.store((tail + 1) % DECODED_QUEUE, Ordering::Relaxed);
    Some(key)
}

fn track_modifiers(code: KeyCode, state: KeyState) {
    let down = matches!(state, KeyState::Down | KeyState::SingleShot);
    match code {
        KeyCode::LShift | KeyCode::RShift => SHIFT_HELD.store(down, Ordering::Relaxed),
        KeyCode::LControl | KeyCode::RControl => CTRL_HELD.store(down, Ordering::Relaxed),
        _ => {}
    }
}

fn is_repeatable(key: DecodedKey) -> bool {
    match key {
        DecodedKey::Unicode(c) => c == '\u{8}' || (!c.is_control() && c != '\n'),
        DecodedKey::RawKey(
            KeyCode::ArrowLeft
            | KeyCode::ArrowRight
            | KeyCode::ArrowUp
            | KeyCode::ArrowDown
            | KeyCode::Delete
            | KeyCode::Backspace,
        ) => true,
        _ => false,
    }
}

fn note_key_down(code: KeyCode, key: DecodedKey) {
    if !is_repeatable(key) {
        *HELD.lock() = None;
        return;
    }
    let now = interrupts::uptime_ticks();
    let mut held = HELD.lock();
    if let Some(h) = held.as_mut().filter(|h| h.code == code) {
        // Same key still down (hardware typematic). Keep original down_at so
        // software repeat timing stays coherent; refresh the emitted key.
        h.key = key;
        h.last_emit = now;
    } else {
        *held = Some(HeldKey {
            code,
            key,
            down_at: now,
            last_emit: now,
        });
    }
}

fn note_key_up(code: KeyCode) {
    let mut held = HELD.lock();
    if held.map(|h| h.code) == Some(code) {
        *held = None;
    }
}

fn drain_hardware() {
    // Avoid IRQ1 re-entering push_scancode while we hold BUFFER.
    x86_64::instructions::interrupts::without_interrupts(|| {
        crate::input::ps2::poll_scancodes(push_scancode);

        let mut keyboard = KEYBOARD.lock();
        while let Some(scancode) = pop_scancode() {
            if let Ok(Some(ev)) = keyboard.add_byte(scancode) {
                let code = ev.code;
                let state = ev.state;
                track_modifiers(code, state);
                let decoded = keyboard.process_keyevent(ev);
                match state {
                    KeyState::Down | KeyState::SingleShot => {
                        if let Some(key) = decoded {
                            note_key_down(code, key);
                            push_decoded(key);
                        }
                    }
                    KeyState::Up => note_key_up(code),
                }
            }
        }
    });
}

fn take_software_repeat() -> Option<DecodedKey> {
    let now = interrupts::uptime_ticks();
    let mut held = HELD.lock();
    let h = held.as_mut()?;
    if now.wrapping_sub(h.down_at) < REPEAT_DELAY_TICKS {
        return None;
    }
    if now.wrapping_sub(h.last_emit) < REPEAT_RATE_TICKS {
        return None;
    }
    h.last_emit = now;
    Some(h.key)
}

/// Next key from PS/2, serial COM1, or software auto-repeat while a key is held.
pub fn read_key() -> Option<DecodedKey> {
    drain_hardware();

    if let Some(key) = pop_decoded() {
        return Some(key);
    }

    // Software repeat before serial so a quiet COM1 can't starve hold-repeat.
    if let Some(key) = take_software_repeat() {
        return Some(key);
    }

    // UTM often fails to deliver PS/2; serial console typing still works.
    // Terminals already stream hold-repeats as extra bytes — no soft-repeat.
    if let Some(b) = crate::console::serial::try_read_byte() {
        return Some(serial_byte_to_key(b));
    }

    None
}

fn serial_byte_to_key(b: u8) -> DecodedKey {
    match b {
        b'\r' | b'\n' => DecodedKey::Unicode('\n'),
        0x7f | 0x08 => DecodedKey::Unicode('\u{8}'),
        0x03 => DecodedKey::Unicode('\u{3}'), // Ctrl+C
        c if (0x20..0x7f).contains(&c) => DecodedKey::Unicode(c as char),
        _ => DecodedKey::Unicode('\0'),
    }
}
