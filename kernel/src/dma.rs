//! Physically contiguous DMA buffers via the boot frame allocator.

use core::ptr::NonNull;
use spin::Mutex;
use x86_64::structures::paging::{FrameAllocator, PhysFrame, Size4KiB};
use x86_64::{PhysAddr, VirtAddr};

use crate::memory::{self, BootInfoFrameAllocator};

static PHYS_OFFSET: Mutex<Option<VirtAddr>> = Mutex::new(None);
static FRAME_ALLOC: Mutex<Option<BootInfoFrameAllocator>> = Mutex::new(None);

pub fn init(phys_offset: VirtAddr, frame_allocator: BootInfoFrameAllocator) {
    *PHYS_OFFSET.lock() = Some(phys_offset);
    *FRAME_ALLOC.lock() = Some(frame_allocator);
}

pub fn phys_offset() -> VirtAddr {
    PHYS_OFFSET
        .lock()
        .expect("dma: physical memory offset not set")
}

pub fn phys_to_virt(phys: PhysAddr) -> VirtAddr {
    phys_offset() + phys.as_u64()
}

pub fn virt_to_phys(virt: VirtAddr) -> PhysAddr {
    let offset = phys_offset().as_u64();
    let v = virt.as_u64();
    assert!(v >= offset, "virt_to_phys: address below phys map");
    PhysAddr::new(v - offset)
}

pub struct DmaBuffer {
    pub phys: PhysAddr,
    pub virt: VirtAddr,
    pub size: usize,
}

impl DmaBuffer {
    pub fn as_ptr(&self) -> *mut u8 {
        self.virt.as_mut_ptr()
    }

    pub fn as_slice(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.virt.as_ptr(), self.size) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.virt.as_mut_ptr(), self.size) }
    }

    pub fn zero(&mut self) {
        unsafe {
            core::ptr::write_bytes(self.virt.as_mut_ptr::<u8>(), 0, self.size);
        }
    }
}

/// Allocate `pages` contiguous frames (page size from `.env` / `config::PAGE_SIZE`).
pub fn alloc_pages(pages: usize) -> Option<DmaBuffer> {
    use crate::config::PAGE_SIZE;

    if pages == 0 {
        return None;
    }
    let mut guard = FRAME_ALLOC.lock();
    let alloc = guard.as_mut()?;
    let first = alloc.allocate_frame()?;
    let mut last = first;
    for _ in 1..pages {
        let next = alloc.allocate_frame()?;
        // Prefer contiguous; if not contiguous, still usable for virtio single-desc buffers
        // when we allocate one page at a time. For multi-page we require contiguity.
        if next.start_address().as_u64() != last.start_address().as_u64() + PAGE_SIZE as u64 {
            // Non-contiguous: for simplicity fail multi-page requests that aren't contiguous.
            // Single-page callers always succeed if a frame exists.
            if pages > 1 {
                return None;
            }
        }
        last = next;
    }
    let phys = first.start_address();
    let virt = phys_to_virt(phys);
    let size = pages * PAGE_SIZE;
    let mut buf = DmaBuffer { phys, virt, size };
    buf.zero();
    Some(buf)
}

pub fn alloc_zeroed(size: usize) -> Option<DmaBuffer> {
    use crate::config::PAGE_SIZE;

    let pages = size.div_ceil(PAGE_SIZE).max(1);
    let mut buf = alloc_pages(pages)?;
    // Report logical size requested (page-rounded underlying).
    buf.size = pages * PAGE_SIZE;
    Some(buf)
}

/// Typed view helper for descriptor rings.
pub struct DmaArray<T> {
    buf: DmaBuffer,
    len: usize,
    _marker: core::marker::PhantomData<T>,
}

impl<T> DmaArray<T> {
    pub fn new(len: usize) -> Option<Self> {
        let bytes = core::mem::size_of::<T>() * len;
        let buf = alloc_zeroed(bytes)?;
        Some(Self {
            buf,
            len,
            _marker: core::marker::PhantomData,
        })
    }

    pub fn phys(&self) -> PhysAddr {
        self.buf.phys
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        self.buf.virt.as_mut_ptr()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// # Safety
    /// Caller must ensure index is in range and no aliasing.
    pub unsafe fn get_mut(&mut self, index: usize) -> &mut T {
        assert!(index < self.len);
        &mut *self.as_mut_ptr().add(index)
    }
}

#[allow(dead_code)]
pub fn leak_ptr<T>(ptr: NonNull<T>) -> *mut T {
    ptr.as_ptr()
}

#[allow(dead_code)]
pub fn allocate_frame() -> Option<PhysFrame<Size4KiB>> {
    let mut guard = FRAME_ALLOC.lock();
    guard.as_mut()?.allocate_frame()
}

#[allow(dead_code)]
pub fn phys_map_exists() -> bool {
    PHYS_OFFSET.lock().is_some() && memory::heap_info().1
}
