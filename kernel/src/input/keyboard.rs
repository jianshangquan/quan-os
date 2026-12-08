use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use pc_keyboard::{
    layouts, DecodedKey, HandleControl, KeyCode, KeyState, Keyboard, ScancodeSet1,
};
use spin::Mutex;

use crate::arch::interrupts;

const QUEUE_SIZE: usize = 128;
/// Initial delay before hold-repeat (~200 ms @ 100 Hz).
const REPEAT_DELAY_TICKS: u64 = 20;
/// Gap between repeated keys (~30 ms).
const REPEAT_RATE_TICKS: u64 = 3;
/// After key-up, keep "held" this long so UTM Down/Up/Down bursts still count as a hold.
const RELEASE_GRACE_TICKS: u64 = 12; // ~120 ms

const DECODED_QUEUE: usize = 32;

static HEAD: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
static BUFFER: Mutex<[u8; QUEUE_SIZE]> = Mutex::new([0; QUEUE_SIZE]);

static KEYBOARD: Mutex<Keyboard<layouts::Us104Key, ScancodeSet1>> = Mutex::new(Keyboard::new(
    ScancodeSet1::new(),
    layouts::Us104Key,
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
    /// `Some(t)` = key-up seen at tick t; cleared on re-down. Soft-repeat only while `None`.
    up_at: Option<u64>,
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

pub fn key_held() -> bool {
    expire_held();
    HELD.lock().as_ref().is_some_and(|h| h.up_at.is_none())
}

/// Drop pending input and modifiers (after Enter / confirm prompts).
pub fn clear_input() {
    x86_64::instructions::interrupts::without_interrupts(|| {
        while pop_scancode().is_some() {}
        DECODED_HEAD.store(0, Ordering::Relaxed);
        DECODED_TAIL.store(0, Ordering::Relaxed);
        *HELD.lock() = None;
        SHIFT_HELD.store(false, Ordering::Relaxed);
        CTRL_HELD.store(false, Ordering::Relaxed);
    });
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

fn expire_held() {
    let now = interrupts::uptime_ticks();
    let mut held = HELD.lock();
    if let Some(h) = held.as_ref() {
        if let Some(up) = h.up_at {
            if now.wrapping_sub(up) >= RELEASE_GRACE_TICKS {
                *held = None;
            }
        }
    }
}

fn drain_hardware() {
    expire_held();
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
                            let now = interrupts::uptime_ticks();
                            let mut held = HELD.lock();
                            let same = held.as_ref().is_some_and(|h| h.code == code);
                            if same {
                                let emit = if let Some(h) = held.as_mut() {
                                    h.key = key;
                                    h.up_at = None; // still / again down
                                    let gap = now.wrapping_sub(h.last_emit);
                                    // Bounce: ignore makes closer than repeat rate.
                                    // Typematic / UTM re-make: emit when spaced out.
                                    if gap >= REPEAT_RATE_TICKS {
                                        h.last_emit = now;
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                };
                                drop(held);
                                if emit {
                                    push_decoded(key);
                                }
                            } else {
                                if is_repeatable(key) {
                                    *held = Some(HeldKey {
                                        code,
                                        key,
                                        down_at: now,
                                        last_emit: now,
                                        up_at: None,
                                    });
                                } else {
                                    *held = None;
                                }
                                drop(held);
                                push_decoded(key);
                            }
                        }
                    }
                    KeyState::Up => {
                        let now = interrupts::uptime_ticks();
                        let mut held = HELD.lock();
                        if let Some(h) = held.as_mut() {
                            if h.code == code {
                                // Delayed clear — UTM often blips Up between hold repeats.
                                h.up_at = Some(now);
                            }
                        }
                    }
                }
            }
        }
    });
}

fn take_software_repeat() -> Option<DecodedKey> {
    expire_held();
    let now = interrupts::uptime_ticks();
    let mut held = HELD.lock();
    let h = held.as_mut()?;
    // Key-up seen → stop soft-repeat (grace only keeps slot for re-down).
    if h.up_at.is_some() {
        return None;
    }
    if now.wrapping_sub(h.down_at) < REPEAT_DELAY_TICKS {
        return None;
    }
    if now.wrapping_sub(h.last_emit) < REPEAT_RATE_TICKS {
        return None;
    }
    h.last_emit = now;
    Some(h.key)
}

/// Hardware/serial keys only (no soft-repeat).
pub fn read_key_hw() -> Option<DecodedKey> {
    drain_hardware();
    if let Some(key) = pop_decoded() {
        return Some(key);
    }
    if let Some(b) = crate::console::serial::try_read_byte() {
        return Some(serial_byte_to_key(b));
    }
    None
}

/// Soft hold-repeat (at most one event per call).
pub fn read_key_repeat() -> Option<DecodedKey> {
    take_software_repeat()
}

pub fn read_key() -> Option<DecodedKey> {
    if let Some(key) = read_key_hw() {
        return Some(key);
    }
    read_key_repeat()
}

fn serial_byte_to_key(b: u8) -> DecodedKey {
    match b {
        b'\r' | b'\n' => DecodedKey::Unicode('\n'),
        0x7f | 0x08 => DecodedKey::Unicode('\u{8}'),
        0x03 => DecodedKey::Unicode('\u{3}'),
        c if (0x20..0x7f).contains(&c) => DecodedKey::Unicode(c as char),
        _ => DecodedKey::Unicode('\0'),
    }
}
