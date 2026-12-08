use core::fmt;
use spin::Mutex;

use super::font::{self, FONT_HEIGHT, FONT_WIDTH};

pub static CONSOLE: Mutex<Option<Console>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb,
    Bgr,
    U8,
}

#[derive(Clone, Copy, Debug)]
pub struct FramebufferInfo {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub bytes_per_pixel: usize,
    pub pixel_format: PixelFormat,
}

pub struct Console {
    buffer: &'static mut [u8],
    info: FramebufferInfo,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
    fg: Color,
    bg: Color,
}

#[derive(Clone, Copy)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const WHITE: Color = Color {
        r: 220,
        g: 220,
        b: 220,
    };
    pub const BLACK: Color = Color { r: 8, g: 10, b: 16 };
    pub const CYAN: Color = Color {
        r: 80,
        g: 200,
        b: 220,
    };
    pub const GREEN: Color = Color {
        r: 100,
        g: 220,
        b: 140,
    };
}

impl Console {
    pub fn new(buffer: &'static mut [u8], info: FramebufferInfo) -> Self {
        let cols = info.width / FONT_WIDTH;
        let rows = info.height / FONT_HEIGHT;
        let mut console = Self {
            buffer,
            info,
            col: 0,
            row: 0,
            cols,
            rows,
            fg: Color::WHITE,
            bg: Color::BLACK,
        };
        console.clear();
        console
    }

    pub fn clear(&mut self) {
        for byte in self.buffer.iter_mut() {
            *byte = 0;
        }
        for y in 0..self.info.height {
            for x in 0..self.info.width {
                self.put_pixel(x, y, self.bg);
            }
        }
        self.col = 0;
        self.row = 0;
    }

    pub fn set_fg(&mut self, color: Color) {
        self.fg = color;
    }

    pub fn info(&self) -> FramebufferInfo {
        self.info
    }

    pub fn put_pixel_pub(&mut self, x: usize, y: usize, color: Color) {
        self.put_pixel(x, y, color);
    }

    fn put_pixel(&mut self, x: usize, y: usize, color: Color) {
        if x >= self.info.width || y >= self.info.height {
            return;
        }
        let pixel_offset = y * self.info.stride + x;
        let byte_offset = pixel_offset * self.info.bytes_per_pixel;
        if byte_offset + self.info.bytes_per_pixel > self.buffer.len() {
            return;
        }
        let pixel = &mut self.buffer[byte_offset..byte_offset + self.info.bytes_per_pixel];
        match self.info.pixel_format {
            PixelFormat::Rgb => {
                pixel[0] = color.r;
                if self.info.bytes_per_pixel > 1 {
                    pixel[1] = color.g;
                }
                if self.info.bytes_per_pixel > 2 {
                    pixel[2] = color.b;
                }
            }
            PixelFormat::Bgr => {
                pixel[0] = color.b;
                if self.info.bytes_per_pixel > 1 {
                    pixel[1] = color.g;
                }
                if self.info.bytes_per_pixel > 2 {
                    pixel[2] = color.r;
                }
            }
            PixelFormat::U8 => {
                let gray = ((color.r as u16 + color.g as u16 + color.b as u16) / 3) as u8;
                pixel[0] = gray;
            }
        }
    }

    fn draw_char(&mut self, col: usize, row: usize, c: u8, fg: Color, bg: Color) {
        let glyph = font::glyph(c);
        let x0 = col * FONT_WIDTH;
        let y0 = row * FONT_HEIGHT;
        for (dy, row_bits) in glyph.iter().enumerate() {
            for dx in 0..FONT_WIDTH {
                let on = row_bits & (1 << (7 - dx)) != 0;
                self.put_pixel(x0 + dx, y0 + dy, if on { fg } else { bg });
            }
        }
    }

    fn new_line(&mut self) {
        self.col = 0;
        self.row += 1;
        if self.row >= self.rows {
            self.scroll();
            self.row = self.rows - 1;
        }
    }

    fn scroll(&mut self) {
        let row_bytes = FONT_HEIGHT * self.info.stride * self.info.bytes_per_pixel;
        let total = self.rows * row_bytes;
        if total > row_bytes && total <= self.buffer.len() {
            self.buffer.copy_within(row_bytes..total, 0);
        }
        for y in ((self.rows - 1) * FONT_HEIGHT)..self.info.height {
            for x in 0..self.info.width {
                self.put_pixel(x, y, self.bg);
            }
        }
    }

    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.new_line(),
            b'\r' => self.col = 0,
            b'\x08' => {
                if self.col > 0 {
                    self.col -= 1;
                    self.draw_char(self.col, self.row, b' ', self.fg, self.bg);
                }
            }
            byte => {
                if self.col >= self.cols {
                    self.new_line();
                }
                self.draw_char(self.col, self.row, byte, self.fg, self.bg);
                self.col += 1;
            }
        }
    }

    pub fn write_str_bytes(&mut self, s: &str) {
        for ch in s.chars() {
            let byte = if ch.is_ascii() { ch as u8 } else { b'?' };
            self.write_byte(byte);
        }
    }

    pub fn pos(&self) -> (usize, usize) {
        (self.col, self.row)
    }

    pub fn dims(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn set_pos(&mut self, col: usize, row: usize) {
        self.col = col.min(self.cols.saturating_sub(1));
        self.row = row.min(self.rows.saturating_sub(1));
    }

    pub fn put_cell(&mut self, col: usize, row: usize, c: u8, invert: bool) {
        if col >= self.cols || row >= self.rows {
            return;
        }
        let (fg, bg) = if invert {
            (self.bg, self.fg)
        } else {
            (self.fg, self.bg)
        };
        self.draw_char(col, row, c, fg, bg);
    }

    pub fn clear_to_eol(&mut self) {
        let row = self.row;
        for col in self.col..self.cols {
            self.draw_char(col, row, b' ', self.fg, self.bg);
        }
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_str_bytes(s);
        Ok(())
    }
}

pub fn init_raw(buffer: &'static mut [u8], info: FramebufferInfo) {
    *CONSOLE.lock() = Some(Console::new(buffer, info));
}

pub fn force_unlock() {
    unsafe { CONSOLE.force_unlock() };
}

pub fn clear() {
    if let Some(console) = CONSOLE.lock().as_mut() {
        console.clear();
    }
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    super::serial::_print(args);
    if let Some(console) = CONSOLE.lock().as_mut() {
        let _ = console.write_fmt(args);
    }
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::console::_print(format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => {
        $crate::print!("{}\n", format_args!($($arg)*))
    };
}
