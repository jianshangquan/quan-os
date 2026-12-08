#![no_std]
#![no_main]

use core::arch::asm;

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

fn write(s: &str) {
    let _ = syscall(1, 1, s.as_ptr() as u64, s.len() as u64);
}

fn exit(code: u64) -> ! {
    let _ = syscall(0, code, 0, 0);
    loop {}
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    write("hello from userspace\n");
    exit(0);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(255);
}
