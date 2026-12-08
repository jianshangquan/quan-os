use lazy_static::lazy_static;
use spin::Mutex;
use x86_64::instructions::segmentation::{Segment, CS, SS};
use x86_64::instructions::tables::load_tss;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;
use x86_64::VirtAddr;

use crate::config::{DF_STACK_SIZE, SEGMENTATION_USER};
use crate::println;

pub const DOUBLE_FAULT_IST_INDEX: u16 = 0;

lazy_static! {
    static ref TSS: TaskStateSegment = {
        let mut tss = TaskStateSegment::new();
        tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] = {
            const STACK_SIZE: usize = {
                // DF_STACK_SIZE comes from .env (DF_STACK_PAGES * PAGE_SIZE).
                crate::config::DF_STACK_SIZE
            };
            static mut STACK: [u8; STACK_SIZE] = [0; STACK_SIZE];
            let stack_start = VirtAddr::from_ptr(core::ptr::addr_of!(STACK));
            stack_start + STACK_SIZE as u64
        };
        // Ring-0 stack used when interrupting / syscalling from ring 3.
        tss.privilege_stack_table[0] = {
            const STACK_SIZE: usize = 64 * 1024;
            static mut PRIV_STACK: [u8; STACK_SIZE] = [0; STACK_SIZE];
            let stack_start = VirtAddr::from_ptr(core::ptr::addr_of!(PRIV_STACK));
            stack_start + STACK_SIZE as u64
        };
        tss
    };
}

struct Selectors {
    code_selector: SegmentSelector,
    data_selector: SegmentSelector,
    user_code_selector: Option<SegmentSelector>,
    user_data_selector: Option<SegmentSelector>,
    tss_selector: SegmentSelector,
}

lazy_static! {
    static ref GDT: (GlobalDescriptorTable, Selectors) = {
        let mut gdt = GlobalDescriptorTable::new();
        let code_selector = gdt.append(Descriptor::kernel_code_segment());
        let data_selector = gdt.append(Descriptor::kernel_data_segment());

        let (user_code_selector, user_data_selector) = if SEGMENTATION_USER {
            (
                Some(gdt.append(Descriptor::user_code_segment())),
                Some(gdt.append(Descriptor::user_data_segment())),
            )
        } else {
            (None, None)
        };

        let tss_selector = gdt.append(Descriptor::tss_segment(&TSS));
        (
            gdt,
            Selectors {
                code_selector,
                data_selector,
                user_code_selector,
                user_data_selector,
                tss_selector,
            },
        )
    };
}

static LOADED: Mutex<bool> = Mutex::new(false);

pub fn init() {
    GDT.0.load();
    unsafe {
        CS::set_reg(GDT.1.code_selector);
        SS::set_reg(GDT.1.data_selector);
        load_tss(GDT.1.tss_selector);
    }
    *LOADED.lock() = true;

    println!(
        "[ok] GDT segments: kernel code/data{}",
        if SEGMENTATION_USER {
            " + user code/data"
        } else {
            ""
        }
    );
    let _ = DF_STACK_SIZE;
}

pub fn user_segments_enabled() -> bool {
    SEGMENTATION_USER
}

#[allow(dead_code)]
pub fn user_selectors() -> Option<(SegmentSelector, SegmentSelector)> {
    match (GDT.1.user_code_selector, GDT.1.user_data_selector) {
        (Some(c), Some(d)) => Some((c, d)),
        _ => None,
    }
}
