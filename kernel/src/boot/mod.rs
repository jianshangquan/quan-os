//! Limine boot protocol handshake and adapters.

use limine::memory_map::EntryType;
use limine::request::{
    ExecutableCmdlineRequest, FramebufferRequest, HhdmRequest, MemoryMapRequest, ModuleRequest,
    RequestsEndMarker, RequestsStartMarker, StackSizeRequest,
};
use limine::BaseRevision;

use crate::config::KERNEL_STACK_SIZE;
use crate::console::{self, FramebufferInfo, PixelFormat};

#[used]
#[link_section = ".requests_start_marker"]
static START_MARKER: RequestsStartMarker = RequestsStartMarker::new();

/// Latest base revision supported by the `limine` 0.5 crate.
#[used]
#[link_section = ".requests"]
static BASE_REVISION: BaseRevision = BaseRevision::new();

#[used]
#[link_section = ".requests"]
static STACK_SIZE_REQUEST: StackSizeRequest =
    StackSizeRequest::new().with_size(KERNEL_STACK_SIZE as u64);

#[used]
#[link_section = ".requests"]
static HHDM_REQUEST: HhdmRequest = HhdmRequest::new();

#[used]
#[link_section = ".requests"]
static FRAMEBUFFER_REQUEST: FramebufferRequest = FramebufferRequest::new();

#[used]
#[link_section = ".requests"]
static MEMORY_MAP_REQUEST: MemoryMapRequest = MemoryMapRequest::new();

#[used]
#[link_section = ".requests"]
static MODULE_REQUEST: ModuleRequest = ModuleRequest::new();

#[used]
#[link_section = ".requests"]
static CMDLINE_REQUEST: ExecutableCmdlineRequest = ExecutableCmdlineRequest::new();

#[used]
#[link_section = ".requests_end_marker"]
static END_MARKER: RequestsEndMarker = RequestsEndMarker::new();

const MAX_REGIONS: usize = 64;

#[derive(Clone, Copy)]
pub struct PhysRegion {
    pub start: u64,
    pub end: u64,
}

pub struct BootInfo {
    pub hhdm_offset: u64,
    pub regions: [PhysRegion; MAX_REGIONS],
    pub region_count: usize,
}

static mut BOOT: BootInfo = BootInfo {
    hhdm_offset: 0,
    regions: [PhysRegion { start: 0, end: 0 }; MAX_REGIONS],
    region_count: 0,
};

/// Force the linker to keep Limine request sections.
fn touch_requests() {
    assert!(BASE_REVISION.is_supported());
    let _ = &STACK_SIZE_REQUEST;
    let _ = &HHDM_REQUEST;
    let _ = &FRAMEBUFFER_REQUEST;
    let _ = &MEMORY_MAP_REQUEST;
    let _ = &MODULE_REQUEST;
    let _ = &CMDLINE_REQUEST;
    let _ = &START_MARKER;
    let _ = &END_MARKER;
}

fn cmdline_str() -> Option<&'static str> {
    let resp = CMDLINE_REQUEST.get_response()?;
    core::str::from_utf8(resp.cmdline().to_bytes()).ok()
}

/// Parse `exec=NAME` from the Limine executable cmdline, if present.
pub fn cmdline_exec() -> Option<&'static str> {
    let s = cmdline_str()?;
    for part in s.split_whitespace() {
        if let Some(name) = part.strip_prefix("exec=") {
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// Parse `install=DRIVE` from the Limine executable cmdline, if present.
pub fn cmdline_install_drive() -> Option<u8> {
    let s = cmdline_str()?;
    for part in s.split_whitespace() {
        if let Some(n) = part.strip_prefix("install=") {
            return n.parse().ok();
        }
    }
    None
}

/// Collect Limine responses into kernel-owned boot info and init the console.
pub fn init() -> &'static BootInfo {
    touch_requests();

    let hhdm = HHDM_REQUEST
        .get_response()
        .expect("Limine HHDM response missing")
        .offset();

    let mut regions = [PhysRegion { start: 0, end: 0 }; MAX_REGIONS];
    let mut region_count = 0usize;

    if let Some(mmap) = MEMORY_MAP_REQUEST.get_response() {
        for entry in mmap.entries() {
            if entry.entry_type != EntryType::USABLE {
                continue;
            }
            if region_count >= MAX_REGIONS {
                break;
            }
            regions[region_count] = PhysRegion {
                start: entry.base,
                end: entry.base + entry.length,
            };
            region_count += 1;
        }
    }

    if let Some(fb_resp) = FRAMEBUFFER_REQUEST.get_response() {
        if let Some(fb) = fb_resp.framebuffers().next() {
            let bpp = fb.bpp() as usize;
            let bytes_per_pixel = (bpp / 8).max(1);
            let pitch = fb.pitch() as usize;
            let width = fb.width() as usize;
            let height = fb.height() as usize;
            let stride = if bytes_per_pixel == 0 {
                width
            } else {
                pitch / bytes_per_pixel
            };
            let buffer_len = pitch.saturating_mul(height);
            let ptr = fb.addr();
            let buffer = unsafe { core::slice::from_raw_parts_mut(ptr, buffer_len) };
            let pixel_format = match (fb.red_mask_shift(), fb.blue_mask_shift()) {
                (0, _) => PixelFormat::Rgb,
                (_, 0) => PixelFormat::Bgr,
                _ => PixelFormat::Bgr,
            };
            let info = FramebufferInfo {
                width,
                height,
                stride,
                bytes_per_pixel,
                pixel_format,
            };
            console::init_raw(buffer, info);
        }
    }

    unsafe {
        BOOT = BootInfo {
            hhdm_offset: hhdm,
            regions,
            region_count,
        };
        &*core::ptr::addr_of!(BOOT)
    }
}

fn module_by_basename(want: &str) -> Option<&'static [u8]> {
    let resp = MODULE_REQUEST.get_response()?;
    for module in resp.modules() {
        let path = core::str::from_utf8(module.path().to_bytes()).unwrap_or("");
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.eq_ignore_ascii_case(want) {
            let addr = module.addr();
            let size = module.size() as usize;
            return Some(unsafe { core::slice::from_raw_parts(addr, size) });
        }
    }
    None
}

/// Optional Limine module named like `install.img` / `quan-os.img` for the installer.
pub fn install_module() -> Option<&'static [u8]> {
    module_by_basename("install.img").or_else(|| module_by_basename("quan-os.img"))
}

/// Userspace ELF carried as a Limine module (live ISO fallback when not on FAT).
pub fn user_program_module(name: &str) -> Option<&'static [u8]> {
    // Accept `NANO`, `nano`, `nano.elf`, etc.
    let base = name.rsplit('/').next().unwrap_or(name);
    let stem = base.split('.').next().unwrap_or(base);
    module_by_basename(base)
        .or_else(|| module_by_basename(&alloc::format!("{stem}.elf")))
        .or_else(|| {
            // Case variants commonly used on FAT 8.3
            let upper = stem.to_ascii_uppercase();
            module_by_basename(&upper).or_else(|| module_by_basename(&alloc::format!("{upper}.ELF")))
        })
}
