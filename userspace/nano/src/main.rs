//! Minimal nano-style text editor for QuanOS (ring 3).
//! Keys: arrows move · Enter newline · Backspace delete
//!       Ctrl+O save · Ctrl+X exit · Ctrl+G help

#![no_std]
#![no_main]

use core::arch::asm;

const BUF_CAP: usize = 48 * 1024;
const PATH_CAP: usize = 96;

const KEY_LEFT: u64 = 0x100;
const KEY_RIGHT: u64 = 0x101;
const KEY_UP: u64 = 0x102;
const KEY_DOWN: u64 = 0x103;
const KEY_HOME: u64 = 0x104;
const KEY_END: u64 = 0x105;
const KEY_DELETE: u64 = 0x106;

fn syscall(num: u64, a0: u64, a1: u64, a2: u64) -> u64 {
    let ret: u64;
    unsafe {
        asm!(
            "int 0x80",
            in("rax") num,
            in("rdi") a0,
            in("rsi") a1,
            in("rdx") a2,
            lateout("rax") ret,
            options(nostack, preserves_flags),
        );
    }
    ret
}

fn write_stdout(s: &str) {
    let _ = syscall(1, 1, s.as_ptr() as u64, s.len() as u64);
}

fn exit(code: u64) -> ! {
    let _ = syscall(0, code, 0, 0);
    loop {}
}

fn read_key() -> u64 {
    syscall(3, 0, 0, 0)
}

fn load_file(path: &str, buf: &mut [u8]) -> usize {
    let packed = (path.len() as u64) | ((buf.len() as u64) << 32);
    let n = syscall(4, path.as_ptr() as u64, packed, buf.as_mut_ptr() as u64);
    if n == u64::MAX {
        0
    } else {
        n as usize
    }
}

fn save_file(path: &str, data: &[u8]) -> bool {
    let packed = (path.len() as u64) | ((data.len() as u64) << 32);
    syscall(5, path.as_ptr() as u64, packed, data.as_ptr() as u64) == 0
}

fn clear_screen() {
    let _ = syscall(6, 0, 0, 0);
}

fn console_dims() -> (usize, usize) {
    let v = syscall(7, 0, 0, 0);
    let cols = (v & 0xffff) as usize;
    let rows = ((v >> 16) & 0xffff) as usize;
    (cols.max(40), rows.max(10))
}

fn argc() -> usize {
    syscall(8, 0, 0, 0) as usize
}

fn arg(i: usize, out: &mut [u8]) -> usize {
    let n = syscall(9, i as u64, out.as_mut_ptr() as u64, out.len() as u64);
    if n == u64::MAX {
        0
    } else {
        n as usize
    }
}

fn write_byte(b: u8) {
    let tmp = [b];
    let _ = syscall(1, 1, tmp.as_ptr() as u64, 1);
}

// Keep the edit buffer in BSS — a 48KiB stack array overflows the user stack.
static mut EDIT_BUF: [u8; BUF_CAP] = [0; BUF_CAP];

struct Editor {
    len: usize,
    cursor: usize,
    path: [u8; PATH_CAP],
    path_len: usize,
    dirty: bool,
    status: [u8; 64],
    status_len: usize,
    cols: usize,
    rows: usize,
}

impl Editor {
    fn buf(&self) -> &[u8] {
        unsafe { &EDIT_BUF[..self.len] }
    }

    fn buf_cap(&mut self) -> &mut [u8] {
        unsafe { &mut EDIT_BUF }
    }
}

impl Editor {
    fn path_str(&self) -> &str {
        core::str::from_utf8(&self.path[..self.path_len]).unwrap_or("UNTITLED")
    }

    fn set_status(&mut self, msg: &str) {
        let n = msg.len().min(self.status.len());
        self.status[..n].copy_from_slice(&msg.as_bytes()[..n]);
        self.status_len = n;
    }

    fn line_start(&self, mut i: usize) -> usize {
        while i > 0 && unsafe { EDIT_BUF[i - 1] } != b'\n' {
            i -= 1;
        }
        i
    }

    fn line_end(&self, mut i: usize) -> usize {
        while i < self.len && unsafe { EDIT_BUF[i] } != b'\n' {
            i += 1;
        }
        i
    }

    fn cursor_row_col(&self) -> (usize, usize) {
        let mut row = 0usize;
        let mut col = 0usize;
        let buf = self.buf();
        for &b in &buf[..self.cursor.min(buf.len())] {
            if b == b'\n' {
                row += 1;
                col = 0;
            } else {
                col += 1;
            }
        }
        (row, col)
    }

    fn move_to_row_col(&mut self, target_row: usize, target_col: usize) {
        let mut row = 0usize;
        let mut col = 0usize;
        let mut i = 0usize;
        let len = self.len;
        while i < len {
            let b = unsafe { EDIT_BUF[i] };
            if row == target_row && (col == target_col || b == b'\n') {
                self.cursor = i;
                return;
            }
            if b == b'\n' {
                if row == target_row {
                    self.cursor = i;
                    return;
                }
                row += 1;
                col = 0;
            } else {
                col += 1;
            }
            i += 1;
        }
        self.cursor = self.len;
    }

    fn redraw(&self) {
        clear_screen();
        let (cur_row, cur_col) = self.cursor_row_col();
        let view_rows = self.rows.saturating_sub(2).max(1);
        let top = cur_row.saturating_sub(view_rows / 2);

        // Title bar
        write_stdout("  QuanOS nano  ");
        write_stdout(self.path_str());
        if self.dirty {
            write_stdout(" *");
        }
        write_byte(b'\n');

        let mut row = 0usize;
        let mut i = 0usize;
        // skip to top line
        while i < self.len && row < top {
            if unsafe { EDIT_BUF[i] } == b'\n' {
                row += 1;
            }
            i += 1;
        }
        let mut drawn = 0usize;
        let mut col = 0usize;
        while i < self.len && drawn < view_rows {
            let b = unsafe { EDIT_BUF[i] };
            if b == b'\n' {
                write_byte(b'\n');
                drawn += 1;
                col = 0;
            } else {
                if col < self.cols {
                    write_byte(b);
                }
                col += 1;
            }
            i += 1;
        }
        while drawn < view_rows {
            write_byte(b'\n');
            drawn += 1;
        }

        // Status
        write_stdout("^O Write  ^X Exit  ^G Help  ");
        if self.status_len > 0 {
            let _ = syscall(
                1,
                1,
                self.status.as_ptr() as u64,
                self.status_len as u64,
            );
        }
        let _ = (cur_col, top); // silence if unused in some builds
    }

    fn insert(&mut self, b: u8) {
        if self.len >= BUF_CAP {
            self.set_status("buffer full");
            return;
        }
        unsafe {
            EDIT_BUF.copy_within(self.cursor..self.len, self.cursor + 1);
            EDIT_BUF[self.cursor] = b;
        }
        self.cursor += 1;
        self.len += 1;
        self.dirty = true;
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        unsafe {
            EDIT_BUF.copy_within(self.cursor..self.len, self.cursor - 1);
        }
        self.cursor -= 1;
        self.len -= 1;
        self.dirty = true;
    }

    fn delete_forward(&mut self) {
        if self.cursor >= self.len {
            return;
        }
        unsafe {
            EDIT_BUF.copy_within(self.cursor + 1..self.len, self.cursor);
        }
        self.len -= 1;
        self.dirty = true;
    }

    fn save(&mut self) {
        let ok = unsafe { save_file(self.path_str(), &EDIT_BUF[..self.len]) };
        if ok {
            self.dirty = false;
            self.set_status("Wrote file");
        } else {
            self.set_status("Write failed");
        }
    }

    fn handle(&mut self, key: u64) -> bool {
        match key {
            0x18 => return false, // Ctrl+X exit
            0x0f => {
                // Ctrl+O save
                self.save();
            }
            0x07 => {
                self.set_status("Arrows move | ^O save | ^X exit");
            }
            0x08 | 0x7f => self.backspace(),
            KEY_DELETE => self.delete_forward(),
            KEY_LEFT => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                }
            }
            KEY_RIGHT => {
                if self.cursor < self.len {
                    self.cursor += 1;
                }
            }
            KEY_HOME => {
                self.cursor = self.line_start(self.cursor);
            }
            KEY_END => {
                self.cursor = self.line_end(self.cursor);
            }
            KEY_UP => {
                let (row, col) = self.cursor_row_col();
                if row > 0 {
                    self.move_to_row_col(row - 1, col);
                }
            }
            KEY_DOWN => {
                let (row, col) = self.cursor_row_col();
                self.move_to_row_col(row + 1, col);
            }
            0x0a | 0x0d => self.insert(b'\n'),
            k if (0x20..0x7f).contains(&k) => self.insert(k as u8),
            _ => {}
        }
        true
    }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let (cols, rows) = console_dims();
    unsafe {
        EDIT_BUF.fill(0);
    }
    let mut ed = Editor {
        len: 0,
        cursor: 0,
        path: [0; PATH_CAP],
        path_len: 0,
        dirty: false,
        status: [0; 64],
        status_len: 0,
        cols,
        rows,
    };

    // args: [0]=NANO path on disk, [1]=file to edit
    let n = argc();
    let file_idx = if n >= 2 { 1 } else { 0 };
    let mut tmp = [0u8; PATH_CAP];
    let plen = if n >= 2 {
        arg(file_idx, &mut tmp)
    } else {
        let def = b"UNTITLED";
        tmp[..def.len()].copy_from_slice(def);
        def.len()
    };
    if plen == 0 {
        let def = b"UNTITLED";
        ed.path[..def.len()].copy_from_slice(def);
        ed.path_len = def.len();
    } else {
        let n = plen.min(PATH_CAP);
        ed.path[..n].copy_from_slice(&tmp[..n]);
        ed.path_len = n;
    }

    let mut path_tmp = [0u8; PATH_CAP];
    let plen = ed.path_len.min(PATH_CAP);
    path_tmp[..plen].copy_from_slice(&ed.path[..plen]);
    let path_ref = core::str::from_utf8(&path_tmp[..plen]).unwrap_or("UNTITLED");
    ed.len = load_file(path_ref, ed.buf_cap());
    ed.cursor = 0;
    ed.set_status("Ready");

    loop {
        ed.redraw();
        let key = read_key();
        if !ed.handle(key) {
            if ed.dirty {
                ed.set_status("Unsaved — ^O save, ^X again to quit");
                ed.redraw();
                let k2 = read_key();
                if k2 == 0x18 {
                    break;
                }
                if k2 == 0x0f {
                    ed.save();
                }
                continue;
            }
            break;
        }
    }

    clear_screen();
    write_stdout("nano: bye\n");
    exit(0);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(255);
}
