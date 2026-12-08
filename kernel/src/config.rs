//! Compile-time config from the workspace `.env` (via `kernel/build.rs`).

/// Page size in bytes (must be 4096 with the current 4KiB frame mapper).
pub const PAGE_SIZE: usize = parse_usize(env!("QUANOS_PAGE_SIZE"));

/// Kernel heap virtual start address.
pub const HEAP_START: usize = parse_usize(env!("QUANOS_HEAP_START"));

/// Kernel heap size in bytes.
pub const HEAP_SIZE: usize = parse_usize(env!("QUANOS_HEAP_SIZE_MIB")) * 1024 * 1024;

/// Double-fault IST stack size in pages.
pub const DF_STACK_PAGES: usize = parse_usize(env!("QUANOS_DF_STACK_PAGES"));

/// Double-fault IST stack size in bytes.
pub const DF_STACK_SIZE: usize = DF_STACK_PAGES * PAGE_SIZE;

/// Bootloader kernel stack size in bytes.
pub const KERNEL_STACK_SIZE: u64 =
    parse_u64(env!("QUANOS_KERNEL_STACK_SIZE_KIB")) * 1024;

/// When true, GDT also installs ring-3 user code/data segments.
pub const SEGMENTATION_USER: bool = parse_bool(env!("QUANOS_SEGMENTATION_USER"));

/// Absolute LBA of the QuanOS FAT16 data partition (see scripts/dist.sh).
pub const FS_LBA_START: u64 = parse_u64(env!("QUANOS_FS_LBA_START"));

const fn parse_usize(s: &str) -> usize {
    parse_u64(s) as usize
}

const fn parse_u64(s: &str) -> u64 {
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes.len() >= 2 && bytes[0] == b'0' && (bytes[1] == b'x' || bytes[1] == b'X') {
        i = 2;
        let mut n = 0u64;
        while i < bytes.len() {
            let c = bytes[i];
            let v = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => panic!("invalid hex digit in .env"),
            };
            n = (n << 4) + v as u64;
            i += 1;
        }
        return n;
    }
    let mut n = 0u64;
    while i < bytes.len() {
        let c = bytes[i];
        assert!(c >= b'0' && c <= b'9', "invalid decimal digit in .env");
        n = n * 10 + (c - b'0') as u64;
        i += 1;
    }
    n
}

const fn parse_bool(s: &str) -> bool {
    let b = s.as_bytes();
    matches!(b, b"1" | b"true" | b"TRUE" | b"yes" | b"YES")
}
