//! Human input devices.

pub mod keyboard;
pub mod ps2;

pub use keyboard::*;

pub fn init() {
    ps2::init();
}
