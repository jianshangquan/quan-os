//! Line editor, selection, and in-guest clipboard.

use alloc::string::{String, ToString};
use spin::Mutex;

use crate::arch::interrupts;
use crate::console;

const LINE_MAX: usize = 128;
const CURSOR_BLINK_TICKS: u64 = 50; // ~0.5s at 100 Hz PIT
const CLIPBOARD_MAX: usize = 512;

/// In-guest clipboard (host OS paste still arrives as typed keys if the VM injects them).
static CLIPBOARD: Mutex<String> = Mutex::new(String::new());

pub(crate) struct Editor {
    pub(crate) line: String,
    /// Byte index into `line` (ASCII-only input).
    pub(crate) cursor: usize,
    /// Selection anchor; range is between anchor and cursor.
    sel_anchor: Option<usize>,
    /// Screen cell where the editable text starts (after `quan> `).
    origin_col: usize,
    origin_row: usize,
    cursor_on: bool,
    last_blink: u64,
}

impl Editor {
    pub(crate) fn new() -> Self {
        Self {
            line: String::new(),
            cursor: 0,
            sel_anchor: None,
            origin_col: 0,
            origin_row: 0,
            cursor_on: true,
            last_blink: interrupts::uptime_ticks(),
        }
    }

    pub(crate) fn reset_after_prompt(&mut self) {
        if let Some(c) = console::CONSOLE.lock().as_ref() {
            let (col, row) = c.pos();
            self.origin_col = col;
            self.origin_row = row;
        }
        self.line.clear();
        self.cursor = 0;
        self.sel_anchor = None;
        self.cursor_on = true;
        self.last_blink = interrupts::uptime_ticks();
        self.paint_cursor(true);
    }

    fn char_at(&self, idx: usize) -> u8 {
        self.line.as_bytes().get(idx).copied().unwrap_or(b' ')
    }

    fn screen_pos(&self, index: usize) -> (usize, usize) {
        (self.origin_col + index, self.origin_row)
    }

    /// Inclusive-exclusive selection range, if any.
    fn selection(&self) -> Option<(usize, usize)> {
        let a = self.sel_anchor?;
        let (lo, hi) = if a <= self.cursor {
            (a, self.cursor)
        } else {
            (self.cursor, a)
        };
        if lo == hi {
            None
        } else {
            Some((lo, hi))
        }
    }

    pub(crate) fn clear_selection(&mut self) {
        self.sel_anchor = None;
    }

    fn selected_text(&self) -> String {
        if let Some((lo, hi)) = self.selection() {
            self.line[lo..hi].to_string()
        } else {
            self.line.clone()
        }
    }

    pub(crate) fn hide_cursor(&mut self) {
        if !self.cursor_on {
            return;
        }
        let (col, row) = self.screen_pos(self.cursor);
        let invert = self
            .selection()
            .is_some_and(|(lo, hi)| self.cursor >= lo && self.cursor < hi);
        if let Some(c) = console::CONSOLE.lock().as_mut() {
            c.put_cell(col, row, self.char_at(self.cursor), invert);
        }
        self.cursor_on = false;
    }

    fn paint_cursor(&mut self, on: bool) {
        let (col, row) = self.screen_pos(self.cursor);
        if let Some(c) = console::CONSOLE.lock().as_mut() {
            c.put_cell(col, row, self.char_at(self.cursor), on);
            c.set_pos(col, row);
        }
        self.cursor_on = on;
    }

    pub(crate) fn redraw(&mut self) {
        self.hide_cursor();
        let sel = self.selection();
        if let Some(c) = console::CONSOLE.lock().as_mut() {
            c.set_pos(self.origin_col, self.origin_row);
            for (i, ch) in self.line.bytes().enumerate() {
                let invert = sel.is_some_and(|(lo, hi)| i >= lo && i < hi);
                let (col, row) = (self.origin_col + i, self.origin_row);
                c.put_cell(col, row, ch, invert);
            }
            c.set_pos(self.origin_col + self.line.len(), self.origin_row);
            c.clear_to_eol();
            let (col, row) = (self.origin_col + self.cursor, self.origin_row);
            c.set_pos(col, row);
        }
        crate::serial_print!("\rquan> {}", self.line);
        self.paint_cursor(true);
        self.last_blink = interrupts::uptime_ticks();
    }

    pub(crate) fn move_cursor(&mut self, new: usize, extend_sel: bool) {
        let new = new.min(self.line.len());
        if extend_sel {
            if self.sel_anchor.is_none() {
                self.sel_anchor = Some(self.cursor);
            }
        } else {
            self.clear_selection();
        }
        if new == self.cursor && !extend_sel {
            self.redraw();
            return;
        }
        self.hide_cursor();
        self.cursor = new;
        self.redraw();
    }

    pub(crate) fn tick_blink(&mut self) {
        let now = interrupts::uptime_ticks();
        if now.wrapping_sub(self.last_blink) < CURSOR_BLINK_TICKS {
            return;
        }
        self.last_blink = now;
        let on = !self.cursor_on;
        self.paint_cursor(on);
    }

    fn delete_selection(&mut self) -> bool {
        let Some((lo, hi)) = self.selection() else {
            return false;
        };
        self.line.replace_range(lo..hi, "");
        self.cursor = lo;
        self.clear_selection();
        true
    }

    pub(crate) fn insert(&mut self, ch: char) {
        if ch.is_control() || !ch.is_ascii() {
            return;
        }
        self.delete_selection();
        if self.line.len() >= LINE_MAX {
            return;
        }
        self.line.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
        self.clear_selection();
        self.redraw();
    }

    pub(crate) fn backspace(&mut self) {
        if self.delete_selection() {
            self.redraw();
            return;
        }
        if self.cursor == 0 {
            return;
        }
        self.cursor -= 1;
        self.line.remove(self.cursor);
        self.clear_selection();
        self.redraw();
    }

    pub(crate) fn delete_forward(&mut self) {
        if self.delete_selection() {
            self.redraw();
            return;
        }
        if self.cursor >= self.line.len() {
            return;
        }
        self.line.remove(self.cursor);
        self.clear_selection();
        self.redraw();
    }

    pub(crate) fn select_all(&mut self) {
        if self.line.is_empty() {
            self.clear_selection();
            self.redraw();
            return;
        }
        self.sel_anchor = Some(0);
        self.cursor = self.line.len();
        self.redraw();
    }

    pub(crate) fn copy(&mut self) {
        let text = self.selected_text();
        if text.is_empty() {
            return;
        }
        let mut clip = CLIPBOARD.lock();
        clip.clear();
        let take = text.len().min(CLIPBOARD_MAX);
        clip.push_str(&text[..take]);
    }

    pub(crate) fn cut(&mut self) {
        if self.selection().is_none() && self.line.is_empty() {
            return;
        }
        // Cut selection, or whole line if nothing selected.
        if self.selection().is_none() {
            self.sel_anchor = Some(0);
            self.cursor = self.line.len();
        }
        self.copy();
        self.delete_selection();
        self.redraw();
    }

    pub(crate) fn paste(&mut self) {
        let text = CLIPBOARD.lock().clone();
        if text.is_empty() {
            return;
        }
        self.delete_selection();
        for ch in text.chars() {
            if self.line.len() >= LINE_MAX {
                break;
            }
            if ch.is_control() || !ch.is_ascii() {
                continue;
            }
            self.line.insert(self.cursor, ch);
            self.cursor += 1;
        }
        self.clear_selection();
        self.redraw();
    }
}

