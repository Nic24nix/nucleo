use nucleo_mm::buddy::{
    managed_span, metadata_word_count, BuddyAllocator, BuddyError, MAX_ORDER, ORDER_COUNT,
    PAGE_SIZE,
};
use nucleo_mm::memmap::{normalize, MemoryKind, MemoryRegion, RegionBuf};

fn r(base: u64, len: u64, kind: MemoryKind) -> MemoryRegion {
    MemoryRegion::new(base, len, kind)
}

fn usable(base: u64, len: u64) -> MemoryRegion {
    r(base, len, MemoryKind::Usable)
}

fn reserved(base: u64, len: u64) -> MemoryRegion {
    r(base, len, MemoryKind::Reserved)
}

fn make_allocator(regions: &[MemoryRegion]) -> (BuddyAllocator<'static>, u64, usize) {
    let (base, span_frames) = managed_span(regions).expect("managed span");
    let words = metadata_word_count(regions);
    let storage = vec![0u64; words].leak();
    let mut buddy = BuddyAllocator::new(storage, base, span_frames);
    for region in regions {
        if region.kind.is_usable() {
            buddy.add_usable_region(region.base, region.len);
        }
    }
    (buddy, base, span_frames)
}

fn manual_allocator(base: u64, span_frames: usize) -> BuddyAllocator<'static> {
    let words = span_frames.div_ceil(64) * (ORDER_COUNT * 2 + 1);
    let storage = vec![0u64; words].leak();
    BuddyAllocator::new(storage, base, span_frames)
}

#[derive(Clone)]
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        (self.next_u32() as usize) % bound
    }
}

#[test]
fn basic_alloc_free_and_alignment() {
    let regions = [usable(0x100000, 0x300000)];
    let (mut buddy, _, _) = make_allocator(&regions);
    let initial = buddy.free_frames();

    let a = buddy.alloc(0).expect("alloc order 0");
    let b = buddy.alloc(2).expect("alloc order 2");
    let c = buddy.alloc(5).expect("alloc order 5");
    assert_eq!(a % PAGE_SIZE, 0);
    assert_eq!(b % (PAGE_SIZE << 2), 0);
    assert_eq!(c % (PAGE_SIZE << 5), 0);
    assert_ne!(a, b);
    assert_ne!(b, c);

    buddy.free(a, 0).expect("free a");
    buddy.free(b, 2).expect("free b");
    buddy.free(c, 5).expect("free c");
    assert_eq!(buddy.free_frames(), initial);
}

#[test]
fn coalescing_reuses_large_block() {
    // 2 MiB aligned region so a full order-9 block is naturally alignable.
    let regions = [usable(0x200000, 0x200000)]; // 2 MiB at 2 MiB boundary
    let (mut buddy, _, _) = make_allocator(&regions);
    let initial = buddy.free_frames();

    let mut blocks = Vec::new();
    for _ in 0..512 {
        blocks.push(buddy.alloc(0).expect("alloc page"));
    }
    assert!(buddy.alloc(0).is_none());
    for (i, addr) in blocks.iter().copied().enumerate() {
        buddy
            .free(addr, 0)
            .unwrap_or_else(|e| panic!("free {i} failed: {e:?}"));
    }
    assert_eq!(buddy.free_frames(), initial);

    let big = buddy.alloc(9).expect("alloc 2 MiB after coalesce");
    assert_eq!(big % (PAGE_SIZE << 9), 0);
    buddy.free(big, 9).expect("free big");
    assert_eq!(buddy.free_frames(), initial);
}

#[test]
fn exhaustion_and_full_recovery() {
    let regions = [usable(0x100000, 0x40000)]; // 256 KiB = 64 pages
    let (mut buddy, _, _) = make_allocator(&regions);
    let initial = buddy.free_frames();
    assert_eq!(initial, 64);

    let mut addrs = Vec::new();
    while let Some(a) = buddy.alloc(0) {
        addrs.push(a);
    }
    assert_eq!(addrs.len(), 64);
    assert_eq!(buddy.free_frames(), 0);
    assert!(buddy.alloc(0).is_none());

    for a in addrs {
        buddy.free(a, 0).expect("free");
    }
    assert_eq!(buddy.free_frames(), initial);
}

#[test]
fn double_free_and_invalid_addresses() {
    let regions = [usable(0x100000, 0x20000)];
    let (mut buddy, base, _) = make_allocator(&regions);

    let a = buddy.alloc(1).expect("alloc");
    buddy.free(a, 1).expect("free once");
    assert_eq!(buddy.free(a, 1), Err(BuddyError::DoubleFree));

    assert_eq!(buddy.free(a + PAGE_SIZE, 1), Err(BuddyError::Unaligned));
    assert_eq!(buddy.free(a, 12), Err(BuddyError::InvalidOrder));
    assert_eq!(buddy.free(0x200000, 0), Err(BuddyError::OutOfRange));

    // Never allocated at this order (but managed): address is inside a free block.
    let b = buddy.alloc(0).expect("alloc b");
    // b was allocated as order 0; freeing as larger aligned order is invalid.
    let wrong_order = if b % (PAGE_SIZE << 2) == 0 { 2 } else { 1 };
    let res = buddy.free(b, wrong_order);
    assert!(matches!(
        res,
        Err(BuddyError::NotAllocated) | Err(BuddyError::Unaligned)
    ));
    // clean up
    buddy.free(b, 0).expect("free b");
    let _ = base;
}

#[test]
fn first_mib_is_excluded_including_crossing_region() {
    let regions = [
        usable(0x0000_0000, 0x0020_0000), // 0..2MiB, must cut below 1MiB
        usable(0x0030_0000, 0x0010_0000), // 3..4MiB
    ];
    let (mut buddy, _, _) = make_allocator(&regions);
    let expected_frames = ((0x0020_0000u64 - 0x0010_0000u64) + 0x0010_0000u64) / PAGE_SIZE;
    assert_eq!(buddy.total_managed_frames() as u64, expected_frames);

    let mut seen = Vec::new();
    while let Some(a) = buddy.alloc(0) {
        assert!(a >= 0x0010_0000, "allocated below 1MiB: {a:#x}");
        assert!(
            (0x0010_0000..0x0020_0000).contains(&a) || (0x0030_0000..0x0040_0000).contains(&a),
            "allocated outside allowed ranges: {a:#x}"
        );
        seen.push(a);
    }
    assert_eq!(seen.len() as u64, expected_frames);
}

#[test]
fn high_addresses_and_holes() {
    let high = 0x1_0000_0000u64; // 4 GiB
    let regions = [
        usable(high, 0x20000),             // 128 KiB
        reserved(high + 0x20000, 0x10000), // hole (non-usable, just to document)
        usable(high + 0x30000, 0x10000),   // 64 KiB after hole
    ];
    let (mut buddy, _, _) = make_allocator(&regions);
    let expected = (0x20000 + 0x10000) / PAGE_SIZE;
    assert_eq!(buddy.total_managed_frames() as u64, expected);

    let mut addrs = Vec::new();
    while let Some(a) = buddy.alloc(0) {
        let in_a = (high..high + 0x20000).contains(&a);
        let in_b = (high + 0x3_0000..high + 0x4_0000).contains(&a);
        assert!(in_a || in_b, "addr in hole or out of range: {a:#x}");
        addrs.push(a);
    }
    assert_eq!(addrs.len() as u64, expected);
    for a in addrs {
        buddy.free(a, 0).expect("free high addr");
    }
    assert_eq!(buddy.free_frames() as u64, expected);
}

#[test]
fn real_qemu_memory_map_total_managed() {
    // Real QEMU map (from M1 log), given as [start..end) — same as normalize test.
    let map: [MemoryRegion; 11] = [
        r(
            0x0000_0000_0000_1000,
            0x0005_1000,
            MemoryKind::BootloaderReclaimable,
        ), // 0x1000..0x52000
        r(0x0000_0000_0005_2000, 0x0004_D000, MemoryKind::Usable), // 0x52000..0x9f000
        r(0x0000_0000_0009_FC00, 0x0000_0400, MemoryKind::Reserved), // 0x9fc00..0xa0000
        r(0x0000_0000_000F_0000, 0x0001_0000, MemoryKind::Reserved), // 0xf0000..0x100000
        r(0x0000_0000_0010_0000, 0x0FDF_0000, MemoryKind::Usable), // 0x100000..0xfef0000
        r(
            0x0000_0000_0FEF_0000,
            0x0000_7000,
            MemoryKind::BootloaderReclaimable,
        ), // 0xfef0000..0xfef7000
        r(
            0x0000_0000_0FEF_7000,
            0x0003_7000,
            MemoryKind::ExecutableAndModules,
        ), // 0xfef7000..0xff2e000
        r(
            0x0000_0000_0FF2_E000,
            0x0001_4000,
            MemoryKind::BootloaderReclaimable,
        ), // 0xff2e000..0xff42000
        r(0x0000_0000_0FF4_2000, 0x0001_B000, MemoryKind::Usable), // 0xff42000..0xff5d000
        r(
            0x0000_0000_0FF5_D000,
            0x0008_2000,
            MemoryKind::BootloaderReclaimable,
        ), // 0xff5d000..0xffdf000
        r(0x0000_0000_0FFD_F000, 0x0002_1000, MemoryKind::Reserved), // 0xffdf000..0x10000000
    ];
    let mut out = RegionBuf::new();
    normalize(&map, &mut out).expect("normalize");

    let expected_bytes = (0x0fef_0000u64 - 0x0010_0000u64) + (0x0ff5_d000u64 - 0x0ff4_2000u64);
    let (mut buddy, _, _) = make_allocator(out.as_slice());
    assert_eq!(
        buddy.total_managed_frames() as u64 * PAGE_SIZE as u64,
        expected_bytes
    );

    // Smoke: allocate and free some blocks.
    let a = buddy.alloc(0).expect("alloc");
    let b = buddy.alloc(MAX_ORDER.min(9)).expect("alloc big");
    buddy.free(a, 0).unwrap();
    buddy.free(b, MAX_ORDER.min(9)).unwrap();
}

#[test]
fn property_random_alloc_free_sequences() {
    let regions = [
        usable(0x100000, 0x400000), // 4 MiB
        usable(0x800000, 0x100000), // 1 MiB hole before
    ];
    let (mut buddy, _, _) = make_allocator(&regions);
    let initial = buddy.free_frames();

    let mut rng = Lcg::new(0xC0FFEE_u64);
    let mut live: Vec<(u64, usize)> = Vec::new();
    for _ in 0..5000 {
        let op = rng.next_usize(100);
        if op < 55 {
            // alloc
            let order = rng.next_usize(6); // 0..=5
            if let Some(addr) = buddy.alloc(order) {
                assert_eq!(addr % (PAGE_SIZE << order), 0);
                // no duplicate/overlap with existing live blocks
                for (other, other_order) in &live {
                    let size = (PAGE_SIZE << order) as u64;
                    let other_size = (PAGE_SIZE << *other_order) as u64;
                    let end = addr + size;
                    let other_end = *other + other_size;
                    let overlap = addr < other_end && *other < end;
                    assert!(
                        !overlap,
                        "overlap {addr:#x}+{size:#x} with {other:#x}+{other_size:#x}"
                    );
                }
                live.push((addr, order));
            }
        } else if !live.is_empty() {
            let idx = rng.next_usize(live.len());
            let (addr, order) = live.swap_remove(idx);
            buddy.free(addr, order).expect("free live block");
        } else {
            // nothing to free; try alloc order 0
            if let Some(addr) = buddy.alloc(0) {
                live.push((addr, 0));
            }
        }
    }

    for (addr, order) in live {
        buddy.free(addr, order).expect("final free");
    }
    assert_eq!(buddy.free_frames(), initial);
}

#[test]
fn new_with_undersized_storage_is_empty_and_safe() {
    // Required for 16 frames: 1 word per bitmap * (12 free + 12 alloc + 1 managed) = 25.
    let mut storage = vec![0u64; 1];
    let mut buddy = BuddyAllocator::new(&mut storage, 0x20_0000, 16);

    assert_eq!(buddy.base(), 0x20_0000);
    assert_eq!(buddy.free_frames(), 0);
    assert_eq!(buddy.total_managed_frames(), 0);
    assert!(buddy.alloc(0).is_none());

    buddy.add_usable_region(0x20_0000, 0x1_0000);
    assert_eq!(buddy.free_frames(), 0);
    assert_eq!(buddy.total_managed_frames(), 0);
}

#[test]
fn add_usable_region_outside_span() {
    let base = 0x20_0000;
    let mut buddy = manual_allocator(base, 16);

    // Fully below span (but above 1 MiB): ignored.
    buddy.add_usable_region(0x10_0000, 0x1_0000);
    assert_eq!(buddy.free_frames(), 0);

    // Fully above span: ignored.
    buddy.add_usable_region(0x30_0000, 0x1_0000);
    assert_eq!(buddy.free_frames(), 0);

    // Crosses the end: only page 0x20f000 lies inside the span.
    buddy.add_usable_region(0x20_f000, 0x2_000);
    assert_eq!(buddy.free_frames(), 1);
    assert_eq!(buddy.total_managed_frames(), 1);
    assert_eq!(buddy.alloc(0), Some(0x20_f000));
}

#[test]
fn add_usable_region_ignores_overlapping_frames() {
    let base = 0x20_0000;
    let mut buddy = manual_allocator(base, 64);

    // First add a small order-2 block (frames 0..4).
    buddy.add_usable_region(base, 0x4_000);
    assert_eq!(buddy.total_managed_frames(), 4);
    assert_eq!(buddy.free_frames(), 4);
    assert_eq!(buddy.free_blocks(2), 1);

    // Then add a larger region containing it: overlapping frames must not be
    // counted a second time. Only 60 new frames are added.
    buddy.add_usable_region(base, 0x4_0000);
    assert_eq!(buddy.total_managed_frames(), 64);
    assert_eq!(buddy.free_frames(), 64);

    // Re-adding a subset of an already managed block is a no-op.
    buddy.add_usable_region(base, 0x1_000);
    assert_eq!(buddy.total_managed_frames(), 64);
    assert_eq!(buddy.free_frames(), 64);
}

#[test]
fn add_usable_region_rounds_unaligned_bounds_inward() {
    let base = 0x20_0000;
    let mut buddy = manual_allocator(base, 64);

    // [0x200001, 0x203000) -> [0x201000, 0x203000): two frames.
    buddy.add_usable_region(base + 1, 0x2_fff);
    // [0x204000, 0x205fff) -> [0x204000, 0x205000): one frame.
    buddy.add_usable_region(base + 0x4_000, 0x1_fff);

    assert_eq!(buddy.total_managed_frames(), 3);
    assert_eq!(buddy.free_frames(), 3);

    let mut addrs = Vec::new();
    while let Some(addr) = buddy.alloc(0) {
        addrs.push(addr);
    }
    addrs.sort_unstable();
    assert_eq!(addrs, vec![base + 0x1_000, base + 0x2_000, base + 0x4_000]);
}
