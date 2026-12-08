use core::sync::atomic::{AtomicUsize, Ordering};
use pc_keyboard::{layouts, DecodedKey, HandleControl, Keyboard, ScancodeSet1};
use spin::Mutex;

const QUEUE_SIZE: usize = 128;

static HEAD: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
static BUFFER: Mutex<[u8; QUEUE_SIZE]> = Mutex::new([0; QUEUE_SIZE]);

static KEYBOARD: Mutex<Keyboard<layouts::Us104Key, ScancodeSet1>> = Mutex::new(Keyboard::new(
    ScancodeSet1::new(),
    layouts::Us104Key,
    HandleControl::Ignore,
));

pub fn push_scancode(scancode: u8) {
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % QUEUE_SIZE;
    if next == TAIL.load(Ordering::Relaxed) {
        // Drop if full.
        return;
    }
    BUFFER.lock()[head] = scancode;
    HEAD.store(next, Ordering::Relaxed);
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

/// Drain scancodes and return the next decoded character, if any.
pub fn read_key() -> Option<DecodedKey> {
    let mut keyboard = KEYBOARD.lock();
    while let Some(scancode) = pop_scancode() {
        if let Ok(Some(key_event)) = keyboard.add_byte(scancode) {
            if let Some(key) = keyboard.process_keyevent(key_event) {
                return Some(key);
            }
        }
    }
    None
}
