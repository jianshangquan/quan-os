//! int 0x80 syscall ABI: rax=number, rdi/rsi/rdx=args; rax=return.
//!
//! 0 exit(code)
//! 1 write(fd=1, buf, len)
//! 2 yield
//! 3 read_key() → key code (blocking)
//! 4 load_file(path, path_len|cap<<32, buf) → nbytes
//! 5 save_file(path, path_len|len<<32, buf) → 0 / -1
//! 6 clear_screen()
//! 7 console_dims() → (rows<<16)|cols
//! 8 argc()
//! 9 arg(index, buf, cap) → nbytes

use alloc::string::String;
use alloc::vec::Vec;
use core::arch::naked_asm;
use pc_keyboard::{DecodedKey, KeyCode};
use x86_64::registers::control::Cr3;
use x86_64::structures::idt::InterruptDescriptorTable;
use x86_64::PrivilegeLevel;
use x86_64::VirtAddr;

use crate::console;
use crate::fs::vfs;
use crate::input;
use crate::print;
use crate::proc;

#[repr(C)]
struct SysArgs {
    num: u64,
    a0: u64,
    a1: u64,
    a2: u64,
}

pub fn init() {}

pub fn init_idt_syscall(idt: &mut InterruptDescriptorTable) {
    unsafe {
        idt[0x80]
            .set_handler_addr(VirtAddr::new(syscall_trampoline as *const () as usize as u64))
            .set_privilege_level(PrivilegeLevel::Ring3);
    }
}

#[unsafe(naked)]
unsafe extern "C" fn syscall_trampoline() {
    naked_asm!(
        "cli",
        "sub rsp, 32",
        "mov qword ptr [rsp], rax",
        "mov qword ptr [rsp+8], rdi",
        "mov qword ptr [rsp+16], rsi",
        "mov qword ptr [rsp+24], rdx",
        "mov rdi, rsp",
        "call {dispatch}",
        "add rsp, 32",
        "iretq",
        dispatch = sym syscall_dispatch,
    );
}

unsafe fn user_slice<'a>(ptr: u64, len: u64) -> Option<&'a [u8]> {
    if ptr == 0 || len > 1024 * 1024 {
        return None;
    }
    Some(core::slice::from_raw_parts(ptr as *const u8, len as usize))
}

unsafe fn user_slice_mut<'a>(ptr: u64, len: u64) -> Option<&'a mut [u8]> {
    if ptr == 0 || len > 1024 * 1024 {
        return None;
    }
    Some(core::slice::from_raw_parts_mut(ptr as *mut u8, len as usize))
}

unsafe fn copy_from_user(ptr: u64, len: usize) -> Option<Vec<u8>> {
    let slice = user_slice(ptr, len as u64)?;
    Some(slice.to_vec())
}

unsafe fn copy_to_user(ptr: u64, data: &[u8]) -> bool {
    let Some(buf) = user_slice_mut(ptr, data.len() as u64) else {
        return false;
    };
    buf.copy_from_slice(data);
    true
}

unsafe fn enter_kernel_cr3() -> u64 {
    let (user_frame, _) = Cr3::read();
    let user_cr3 = user_frame.start_address().as_u64();
    let kern = proc::kernel_cr3();
    core::arch::asm!("mov cr3, {c}", c = in(reg) kern, options(nostack));
    user_cr3
}

unsafe fn leave_kernel_cr3(user_cr3: u64) {
    core::arch::asm!("mov cr3, {c}", c = in(reg) user_cr3, options(nostack));
}

fn encode_key(key: DecodedKey) -> u64 {
    match key {
        DecodedKey::Unicode(c) if c != '\0' => c as u32 as u64,
        DecodedKey::RawKey(KeyCode::ArrowLeft) => 0x100,
        DecodedKey::RawKey(KeyCode::ArrowRight) => 0x101,
        DecodedKey::RawKey(KeyCode::ArrowUp) => 0x102,
        DecodedKey::RawKey(KeyCode::ArrowDown) => 0x103,
        DecodedKey::RawKey(KeyCode::Home) => 0x104,
        DecodedKey::RawKey(KeyCode::End) => 0x105,
        DecodedKey::RawKey(KeyCode::Delete) => 0x106,
        DecodedKey::RawKey(KeyCode::Backspace) => 0x08,
        _ => 0,
    }
}

fn read_key_blocking() -> u64 {
    loop {
        x86_64::instructions::interrupts::enable();
        while let Some(key) = input::read_key_hw() {
            let code = encode_key(key);
            if code != 0 {
                return code;
            }
        }
        if let Some(key) = input::read_key_repeat() {
            let code = encode_key(key);
            if code != 0 {
                return code;
            }
        }
        x86_64::instructions::hlt();
    }
}

#[no_mangle]
unsafe extern "C" fn syscall_dispatch(args: *mut SysArgs) -> u64 {
    let a = &*args;
    match a.num {
        0 => proc::finish_exit(a.a0),
        1 => {
            if a.a0 != 1 {
                return u64::MAX;
            }
            let Some(buf) = copy_from_user(a.a1, a.a2 as usize) else {
                return u64::MAX;
            };
            let user = enter_kernel_cr3();
            for &b in &buf {
                if b == b'\n' {
                    print!("\n");
                } else if (0x20..0x7f).contains(&b) || b == b'\t' {
                    print!("{}", b as char);
                } else if b == 0x08 {
                    print!("\u{8}");
                }
            }
            let n = buf.len() as u64;
            leave_kernel_cr3(user);
            n
        }
        2 => 0,
        3 => {
            let user = enter_kernel_cr3();
            let k = read_key_blocking();
            leave_kernel_cr3(user);
            k
        }
        4 => {
            let path_len = (a.a1 & 0xffff) as usize;
            let cap = ((a.a1 >> 32) as usize).min(256 * 1024);
            let Some(path_bytes) = copy_from_user(a.a0, path_len) else {
                return u64::MAX;
            };
            let Ok(path) = core::str::from_utf8(&path_bytes) else {
                return u64::MAX;
            };
            let path = String::from(path);
            let user = enter_kernel_cr3();
            let data = match vfs::cat(&path) {
                Ok(data) => data,
                Err(_) => Vec::new(),
            };
            leave_kernel_cr3(user);
            let n = data.len().min(cap);
            if !copy_to_user(a.a2, &data[..n]) {
                return u64::MAX;
            }
            n as u64
        }
        5 => {
            let path_len = (a.a1 & 0xffff) as usize;
            let data_len = ((a.a1 >> 32) as usize).min(256 * 1024);
            let Some(path_bytes) = copy_from_user(a.a0, path_len) else {
                return u64::MAX;
            };
            let Some(data) = copy_from_user(a.a2, data_len) else {
                return u64::MAX;
            };
            let Ok(path) = core::str::from_utf8(&path_bytes) else {
                return u64::MAX;
            };
            let path = String::from(path);
            let user = enter_kernel_cr3();
            let rc = match vfs::write_file(&path, &data) {
                Ok(()) => 0,
                Err(_) => u64::MAX,
            };
            leave_kernel_cr3(user);
            rc
        }
        6 => {
            let user = enter_kernel_cr3();
            console::clear();
            leave_kernel_cr3(user);
            0
        }
        7 => {
            let user = enter_kernel_cr3();
            let dims = if let Some(c) = console::CONSOLE.lock().as_ref() {
                let (cols, rows) = c.dims();
                ((rows as u64) << 16) | (cols as u64)
            } else {
                (25u64 << 16) | 80
            };
            leave_kernel_cr3(user);
            dims
        }
        8 => {
            let user = enter_kernel_cr3();
            let n = proc::exec_argc() as u64;
            leave_kernel_cr3(user);
            n
        }
        9 => {
            let idx = a.a0 as usize;
            let cap = a.a2 as usize;
            let user = enter_kernel_cr3();
            let s = proc::exec_arg(idx);
            leave_kernel_cr3(user);
            match s {
                Some(s) => {
                    let n = s.len().min(cap);
                    if !copy_to_user(a.a1, &s.as_bytes()[..n]) {
                        return u64::MAX;
                    }
                    n as u64
                }
                None => u64::MAX,
            }
        }
        _ => u64::MAX,
    }
}
