//! Host tests for the pure paging planner in `nucleo-mm`.

use std::cell::RefCell;
use std::rc::Rc;

use nucleo_mm::paging::{
    entry_bits, find_mmio_window, map_page, map_range, pat_bits_for, pd_index, pdpt_index,
    pml4_index, pt_index, Leaf, MapError, MapRequest, OpBuf, OpSink, PageFlags, PageMapping,
    PageSizePolicy, PatBits, PatMemoryType, PhysRange, TableAccess, ENTRIES_PER_TABLE,
    KERNEL_IMAGE_VIRT_BASE, LARGE_PAGE_SIZE, PAGE_SIZE,
};

const ADDR_MASK: u64 = 0x000f_ffff_ffff_f000;

#[derive(Default)]
struct Inner {
    frames: Vec<Vec<u64>>,
    next: u64,
    applied_ops: u64,
}

#[derive(Clone, Default)]
struct Harness {
    inner: Rc<RefCell<Inner>>,
}

struct Access(Harness);
struct Sink(Harness);

impl Harness {
    fn new() -> Self {
        Self::default()
    }

    fn root(&self) -> u64 {
        let mut inner = self.inner.borrow_mut();
        let id = inner.next;
        inner.next += 1;
        inner.frames.push(vec![0; ENTRIES_PER_TABLE]);
        id * PAGE_SIZE
    }

    fn next_frame(&self) -> u64 {
        self.inner.borrow().next
    }

    fn applied_ops(&self) -> u64 {
        self.inner.borrow().applied_ops
    }

    fn entry(&self, table: u64, index: usize) -> u64 {
        self.inner.borrow().frames[(table / PAGE_SIZE) as usize][index]
    }

    fn handles(&self) -> (Access, Sink) {
        (Access(self.clone()), Sink(self.clone()))
    }
}

impl TableAccess for Access {
    fn read_entry(&self, table_phys: u64, index: usize) -> u64 {
        self.0.entry(table_phys, index)
    }

    fn alloc_table(&mut self) -> Option<u64> {
        let mut inner = self.0.inner.borrow_mut();
        let id = inner.next;
        inner.next = inner.next.checked_add(1)?;
        inner.frames.push(vec![0; ENTRIES_PER_TABLE]);
        Some(id * PAGE_SIZE)
    }
}

impl OpSink for Sink {
    fn apply(&mut self, ops: &[nucleo_mm::paging::MapOp]) {
        use nucleo_mm::paging::MapOp;
        let mut inner = self.0.inner.borrow_mut();
        inner.applied_ops += ops.len() as u64;
        for op in ops {
            match *op {
                MapOp::ZeroTable { phys } => inner.frames[(phys / PAGE_SIZE) as usize].fill(0),
                MapOp::Write {
                    table_phys,
                    index,
                    value,
                } => inner.frames[(table_phys / PAGE_SIZE) as usize][index] = value,
            }
        }
    }
}

fn pat_msr(slots: [u8; 8]) -> u64 {
    slots.iter().enumerate().fold(0u64, |acc, (slot, value)| {
        acc | ((*value as u64) << (slot * 8))
    })
}

#[test]
fn indices_match_x86_64_bit_positions() {
    let kernel = 0xffff_ffff_8000_0000;
    assert_eq!(pml4_index(kernel), 511);
    assert_eq!(pdpt_index(kernel), 510);
    assert_eq!(pd_index(kernel), 0);
    assert_eq!(pt_index(kernel), 0);

    assert_eq!(pml4_index(0xffff_8000_0000_0000), 256);
    assert_eq!(pml4_index(0xffff_a000_0000_0000), 320);
}

#[test]
fn entry_bits_encodes_pat_bit_and_validates_alignment() {
    let base = PageFlags {
        writable: true,
        nx: true,
        ..PageFlags::default()
    };

    let page4k = entry_bits(
        0x2000,
        PageFlags { pat: true, ..base },
        nucleo_mm::paging::Level::Pt,
    )
    .expect("4 KiB entry");
    assert_ne!(page4k & (1 << 7), 0);
    assert_eq!(page4k & (1 << 12), 0);
    assert_ne!(page4k & (1 << 63), 0);

    let page2m = entry_bits(
        0x20_0000,
        PageFlags {
            huge: true,
            pat: true,
            ..base
        },
        nucleo_mm::paging::Level::Pd,
    )
    .expect("2 MiB entry");
    assert_ne!(page2m & (1 << 7), 0, "PS must be set");
    assert_ne!(page2m & (1 << 12), 0, "PAT moves to bit 12 for 2 MiB");

    assert!(entry_bits(
        0x1000,
        PageFlags { huge: true, ..base },
        nucleo_mm::paging::Level::Pt
    )
    .is_none());
    assert!(entry_bits(0x0800, base, nucleo_mm::paging::Level::Pt).is_none());
    assert!(entry_bits(1 << 52, base, nucleo_mm::paging::Level::Pt).is_none());
}

#[test]
fn pat_slot_selection_accepts_uc_and_wb_without_writing_msr() {
    let msr = pat_msr([0x06, 0x04, 0x00, 0x05, 0x01, 0x00, 0x00, 0x04]);
    assert_eq!(
        pat_bits_for(msr, PatMemoryType::Uncacheable),
        Some(PatBits::from_slot(2))
    );
    assert_eq!(
        pat_bits_for(msr, PatMemoryType::WriteBack),
        Some(PatBits::from_slot(0))
    );
    assert_eq!(
        pat_bits_for(msr, PatMemoryType::WriteCombining),
        Some(PatBits::from_slot(1))
    );

    let no_uc = pat_msr([0x06; 8]);
    assert_eq!(pat_bits_for(no_uc, PatMemoryType::Uncacheable), None);
}

#[test]
fn map_page_allocates_intermediate_tables_only_once() {
    let harness = Harness::new();
    let root = harness.root();
    let (mut access, mut sink) = harness.handles();
    let flags = PageFlags {
        writable: true,
        nx: true,
        ..PageFlags::default()
    };
    let va = 0xffff_ffff_8000_1000;
    let pa = 0x20_1000;
    let mut ops = OpBuf::new();

    map_page(
        PageMapping {
            root_phys: root,
            va,
            pa,
            flags,
            leaf: Leaf::Page4K,
        },
        &mut access,
        &mut sink,
        &mut ops,
    )
    .expect("first mapping");

    let pdpt = harness.entry(root, pml4_index(va)) & ADDR_MASK;
    let pd = harness.entry(pdpt, pdpt_index(va)) & ADDR_MASK;
    let pt = harness.entry(pd, pd_index(va)) & ADDR_MASK;
    assert_ne!(pt, 0);
    assert_eq!(
        harness.entry(pt, pt_index(va)),
        entry_bits(pa, flags, nucleo_mm::paging::Level::Pt).expect("leaf entry")
    );

    let tables_after_first = harness.next_frame();
    map_page(
        PageMapping {
            root_phys: root,
            va: va + PAGE_SIZE,
            pa: pa + PAGE_SIZE,
            flags,
            leaf: Leaf::Page4K,
        },
        &mut access,
        &mut sink,
        &mut ops,
    )
    .expect("second mapping shares the same tables");
    assert_eq!(harness.next_frame(), tables_after_first);
}

#[test]
fn map_range_prefers_large_pages_and_reports_leaf_count() {
    let harness = Harness::new();
    let root = harness.root();
    let (mut access, mut sink) = harness.handles();
    let va = 0xffff_ffff_8000_0000;
    let count = map_range(
        MapRequest {
            root_phys: root,
            va,
            pa: 0,
            len: LARGE_PAGE_SIZE + PAGE_SIZE,
            flags: PageFlags {
                writable: true,
                nx: true,
                ..PageFlags::default()
            },
            policy: PageSizePolicy::Prefer2M,
        },
        &mut access,
        &mut sink,
    )
    .expect("range mapping");
    assert_eq!(count, 2);

    let pdpt = harness.entry(root, pml4_index(va)) & ADDR_MASK;
    let pd = harness.entry(pdpt, pdpt_index(va)) & ADDR_MASK;
    assert_ne!(
        harness.entry(pd, pd_index(va)) & (1 << 7),
        0,
        "first leaf is 2 MiB"
    );
    assert_ne!(
        harness.entry(pd, pd_index(va) + 1) & ADDR_MASK,
        0,
        "second leaf has a PT"
    );
}

#[test]
fn map_range_always4k_uses_one_leaf_per_page() {
    let harness = Harness::new();
    let root = harness.root();
    let (mut access, mut sink) = harness.handles();
    let count = map_range(
        MapRequest {
            root_phys: root,
            va: 0xffff_8000_0000_0000,
            pa: 0x10_0000,
            len: 3 * PAGE_SIZE,
            flags: PageFlags::default(),
            policy: PageSizePolicy::Always4K,
        },
        &mut access,
        &mut sink,
    )
    .expect("range mapping");
    assert_eq!(count, 3);
}

#[test]
fn mmio_window_skips_ranges_that_reach_the_hhdm_mapping() {
    let hhdm = 0xffff_8000_0000_0000;
    let small = [PhysRange::new(0, 0x100_0000)];
    assert_eq!(
        find_mmio_window(hhdm, &small, 0xffff_a000_0000_0000),
        Some(0xffff_a000_0000_0000)
    );

    let wide = [PhysRange::new(0, 0x2000_0000_0000 + 0x1000)];
    assert_eq!(
        find_mmio_window(hhdm, &wide, 0xffff_a000_0000_0000),
        Some(0xffff_a080_0000_0000)
    );

    assert_eq!(find_mmio_window(hhdm, &[], KERNEL_IMAGE_VIRT_BASE), None);
}

#[test]
fn noncanonical_virtual_addresses_are_rejected() {
    let harness = Harness::new();
    let root = harness.root();
    let (mut access, mut sink) = harness.handles();
    let mut ops = OpBuf::new();
    let flags = PageFlags::default();

    for va in [0x0000_8000_0000_0000, 0xffff_7fff_ffff_ffff] {
        assert_eq!(
            map_page(
                PageMapping {
                    root_phys: root,
                    va,
                    pa: 0x20_0000,
                    flags,
                    leaf: Leaf::Page4K,
                },
                &mut access,
                &mut sink,
                &mut ops,
            ),
            Err(MapError::NonCanonical),
            "map_page accepted non-canonical {va:#018x}"
        );
        assert_eq!(
            map_range(
                MapRequest {
                    root_phys: root,
                    va,
                    pa: 0x20_0000,
                    len: PAGE_SIZE,
                    flags,
                    policy: PageSizePolicy::Always4K,
                },
                &mut access,
                &mut sink,
            ),
            Err(MapError::NonCanonical),
            "map_range accepted non-canonical {va:#018x}"
        );
    }
    assert_eq!(harness.applied_ops(), 0);
}

#[test]
fn range_overflow_and_empty_range_produce_no_ops() {
    let harness = Harness::new();
    let root = harness.root();
    let (mut access, mut sink) = harness.handles();
    let flags = PageFlags::default();

    let va_overflow = map_range(
        MapRequest {
            root_phys: root,
            va: 0xffff_ffff_ffff_f000,
            pa: 0x20_0000,
            len: 2 * PAGE_SIZE,
            flags,
            policy: PageSizePolicy::Always4K,
        },
        &mut access,
        &mut sink,
    );
    assert_eq!(
        va_overflow,
        Err(MapError::Overflow),
        "virtual end overflow was accepted"
    );

    let pa_overflow = map_range(
        MapRequest {
            root_phys: root,
            va: 0xffff_8000_0000_0000,
            pa: 0x000f_ffff_ffff_f000,
            len: 2 * PAGE_SIZE,
            flags,
            policy: PageSizePolicy::Always4K,
        },
        &mut access,
        &mut sink,
    );
    assert_eq!(
        pa_overflow,
        Err(MapError::Overflow),
        "physical end overflow was accepted"
    );

    let empty = map_range(
        MapRequest {
            root_phys: root,
            va: 0xffff_8000_0000_0000,
            pa: 0x20_0000,
            len: 0,
            flags,
            policy: PageSizePolicy::Always4K,
        },
        &mut access,
        &mut sink,
    );
    assert_eq!(empty, Err(MapError::EmptyRange), "empty range was accepted");
    assert_eq!(harness.applied_ops(), 0);
}

#[test]
fn remap_to_a_different_destination_is_rejected_without_changing_the_entry() {
    let harness = Harness::new();
    let root = harness.root();
    let (mut access, mut sink) = harness.handles();
    let flags = PageFlags {
        writable: true,
        ..PageFlags::default()
    };
    let va = 0xffff_ffff_8000_2000;
    let mut ops = OpBuf::new();

    map_page(
        PageMapping {
            root_phys: root,
            va,
            pa: 0x20_0000,
            flags,
            leaf: Leaf::Page4K,
        },
        &mut access,
        &mut sink,
        &mut ops,
    )
    .expect("initial mapping");

    let pdpt = harness.entry(root, pml4_index(va)) & ADDR_MASK;
    let pd = harness.entry(pdpt, pdpt_index(va)) & ADDR_MASK;
    let pt = harness.entry(pd, pd_index(va)) & ADDR_MASK;
    let before = harness.entry(pt, pt_index(va));
    let ops_before = harness.applied_ops();

    let conflicting = map_page(
        PageMapping {
            root_phys: root,
            va,
            pa: 0x30_0000,
            flags,
            leaf: Leaf::Page4K,
        },
        &mut access,
        &mut sink,
        &mut ops,
    );
    assert_eq!(
        conflicting,
        Err(MapError::Conflict),
        "conflicting remap was accepted"
    );
    assert_eq!(harness.entry(pt, pt_index(va)), before);
    assert_eq!(harness.applied_ops(), ops_before);
}

#[test]
fn pat_selection_skips_wc_slots_and_finds_uc_and_wb() {
    // UC- has no separate IA32_PAT encoding: both UC and UC- are 0x00 here.
    let msr = pat_msr([0x06, 0x00, 0x01, 0x05, 0x04, 0x00, 0x00, 0x04]);
    assert_eq!(
        pat_bits_for(msr, PatMemoryType::Uncacheable),
        Some(PatBits::from_slot(1)),
        "WC in slot 4 and slot 7 must not be selected for MMIO"
    );
    assert_eq!(
        pat_bits_for(msr, PatMemoryType::WriteBack),
        Some(PatBits::from_slot(0))
    );

    let wc_without_uc = pat_msr([0x06, 0x04, 0x01, 0x04, 0x06, 0x04, 0x05, 0x04]);
    assert_eq!(
        pat_bits_for(wc_without_uc, PatMemoryType::Uncacheable),
        None
    );
}

#[test]
fn mmio_window_rejects_hhdm_and_kernel_overlap() {
    let hhdm = 0xffff_8000_0000_0000;
    let covering_hhdm = [PhysRange::new(0, KERNEL_IMAGE_VIRT_BASE - hhdm)];
    assert_eq!(
        find_mmio_window(hhdm, &covering_hhdm, 0xffff_a000_0000_0000),
        None,
        "no PML4 slot is free below the kernel image"
    );

    assert_eq!(
        find_mmio_window(hhdm, &[], KERNEL_IMAGE_VIRT_BASE),
        None,
        "PML4[511] belongs to the kernel image"
    );

    let safe = [PhysRange::new(0, 0x100_0000)];
    let window = find_mmio_window(hhdm, &safe, 0xffff_a000_0000_0000).expect("free window");
    assert!(window + WINDOW_SIZE_FOR_TEST <= KERNEL_IMAGE_VIRT_BASE);
    assert!(window >= hhdm + safe[0].len);
}

const WINDOW_SIZE_FOR_TEST: u64 = 1 << 39;

#[test]
fn nx_and_physical_address_encoding_are_exact() {
    let high_phys = 0x000f_ffff_ffff_f000;

    let without_nx = entry_bits(
        high_phys,
        PageFlags::default(),
        nucleo_mm::paging::Level::Pt,
    )
    .expect("high physical address");
    assert_eq!(without_nx & ADDR_MASK, high_phys);
    assert_eq!(without_nx & (1 << 63), 0);

    let with_nx = entry_bits(
        high_phys,
        PageFlags {
            nx: true,
            ..PageFlags::default()
        },
        nucleo_mm::paging::Level::Pt,
    )
    .expect("high physical address with NX");
    assert_ne!(with_nx & (1 << 63), 0);

    assert!(entry_bits(1 << 52, PageFlags::default(), nucleo_mm::paging::Level::Pt).is_none());
    assert!(entry_bits(
        0x0010_0000_0000_1000,
        PageFlags::default(),
        nucleo_mm::paging::Level::Pt
    )
    .is_none());
}
