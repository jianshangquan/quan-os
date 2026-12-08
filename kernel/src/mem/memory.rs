use linked_list_allocator::LockedHeap;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PhysFrame, Size4KiB,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::boot::{BootInfo, PhysRegion};
pub use crate::config::{HEAP_SIZE, HEAP_START, PAGE_SIZE};

#[global_allocator]
pub static ALLOCATOR: LockedHeap = LockedHeap::empty();

static mut USABLE_BYTES: u64 = 0;
static mut HEAP_INITIALIZED: bool = false;

pub fn usable_memory_bytes() -> u64 {
    unsafe { USABLE_BYTES }
}

/// Approximate used heap bytes via free-list walk is not exposed; report capacity.
pub fn heap_info() -> (usize, bool) {
    unsafe { (HEAP_SIZE, HEAP_INITIALIZED) }
}

pub fn page_size() -> usize {
    PAGE_SIZE
}

pub struct BootInfoFrameAllocator {
    regions: [PhysRegion; 64],
    region_count: usize,
    next: usize,
}

impl BootInfoFrameAllocator {
    /// Create a frame allocator from Limine usable memory regions (copied).
    ///
    /// # Safety
    /// Caller must ensure usable frames are not used elsewhere.
    pub unsafe fn init(boot: &BootInfo) -> Self {
        let mut usable = 0u64;
        for i in 0..boot.region_count {
            let r = boot.regions[i];
            usable += r.end.saturating_sub(r.start);
        }
        unsafe {
            USABLE_BYTES = usable;
        }

        let mut regions = [PhysRegion { start: 0, end: 0 }; 64];
        regions[..boot.region_count].copy_from_slice(&boot.regions[..boot.region_count]);

        Self {
            regions,
            region_count: boot.region_count,
            next: 0,
        }
    }

    fn usable_frames(&self) -> impl Iterator<Item = PhysFrame> + '_ {
        self.regions[..self.region_count]
            .iter()
            .flat_map(|r| (r.start..r.end).step_by(PAGE_SIZE))
            .map(|addr| PhysFrame::containing_address(PhysAddr::new(addr)))
    }
}

unsafe impl FrameAllocator<Size4KiB> for BootInfoFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        let frame = self.usable_frames().nth(self.next);
        self.next += 1;
        frame
    }
}

/// Initialize a new OffsetPageTable using the Limine HHDM offset.
///
/// # Safety
/// Physical memory must be mapped at `physical_memory_offset`.
pub unsafe fn init(physical_memory_offset: VirtAddr) -> OffsetPageTable<'static> {
    let level_4_table = active_level_4_table(physical_memory_offset);
    OffsetPageTable::new(level_4_table, physical_memory_offset)
}

/// # Safety
/// Physical memory must be mapped at the given offset.
unsafe fn active_level_4_table(physical_memory_offset: VirtAddr) -> &'static mut PageTable {
    use x86_64::registers::control::Cr3;

    let (level_4_table_frame, _) = Cr3::read();
    let phys = level_4_table_frame.start_address();
    let virt = physical_memory_offset + phys.as_u64();
    let page_table_ptr: *mut PageTable = virt.as_mut_ptr();
    &mut *page_table_ptr
}

/// Map a physical MMIO range into the Limine HHDM window (Limine HHDM is RAM-only).
pub fn map_physical_range(
    mapper: &mut OffsetPageTable<'_>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
    phys_offset: VirtAddr,
    phys_start: u64,
    phys_end: u64,
) -> Result<(), &'static str> {
    use x86_64::structures::paging::mapper::MapToError;
    use x86_64::structures::paging::PageTableFlags as Flags;

    let flags = Flags::PRESENT | Flags::WRITABLE | Flags::NO_CACHE;
    let start = phys_start & !0xfff;
    let end = (phys_end + 0xfff) & !0xfff;
    let mut addr = start;
    while addr < end {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(phys_offset.as_u64() + addr));
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(addr));
        unsafe {
            match mapper.map_to(page, frame, flags, frame_allocator) {
                Ok(flush) => flush.flush(),
                Err(MapToError::PageAlreadyMapped(_)) => {}
                Err(MapToError::ParentEntryHugePage) => {
                    // Covered by an existing huge page — skip.
                }
                Err(MapToError::FrameAllocationFailed) => {
                    return Err("mmio: frame allocation failed");
                }
            }
        }
        addr += PAGE_SIZE as u64;
    }
    Ok(())
}

pub fn init_heap(
    mapper: &mut impl Mapper<Size4KiB>,
    frame_allocator: &mut impl FrameAllocator<Size4KiB>,
) -> Result<(), &'static str> {
    use x86_64::structures::paging::PageTableFlags as Flags;

    let page_range = {
        let heap_start = VirtAddr::new(HEAP_START as u64);
        let heap_end = heap_start + HEAP_SIZE as u64 - 1u64;
        let heap_start_page = Page::containing_address(heap_start);
        let heap_end_page = Page::containing_address(heap_end);
        Page::range_inclusive(heap_start_page, heap_end_page)
    };

    for page in page_range {
        let frame = frame_allocator
            .allocate_frame()
            .ok_or("frame allocator out of memory")?;
        let flags = Flags::PRESENT | Flags::WRITABLE;
        unsafe {
            mapper
                .map_to(page, frame, flags, frame_allocator)
                .map_err(|_| "map_to failed")?
                .flush();
        }
    }

    unsafe {
        ALLOCATOR.lock().init(HEAP_START as *mut u8, HEAP_SIZE);
        HEAP_INITIALIZED = true;
    }

    Ok(())
}
