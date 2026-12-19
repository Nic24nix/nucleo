use nucleo_mm::memmap::{
    normalize, MemoryKind, MemoryRegion, NormalizeError, RegionBuf, MAX_REGIONS, PAGE_SIZE,
};

fn r(base: u64, len: u64, kind: MemoryKind) -> MemoryRegion {
    MemoryRegion::new(base, len, kind)
}

fn usable(base: u64, len: u64) -> MemoryRegion {
    r(base, len, MemoryKind::Usable)
}

fn reserved(base: u64, len: u64) -> MemoryRegion {
    r(base, len, MemoryKind::Reserved)
}

fn kinds_values() -> Vec<(u64, MemoryKind)> {
    vec![
        (0, MemoryKind::Usable),
        (1, MemoryKind::Reserved),
        (2, MemoryKind::AcpiReclaimable),
        (3, MemoryKind::AcpiNvs),
        (4, MemoryKind::BadMemory),
        (5, MemoryKind::BootloaderReclaimable),
        (6, MemoryKind::ExecutableAndModules),
        (7, MemoryKind::Framebuffer),
    ]
}

#[test]
fn memory_kind_is_1_to_1_with_limine() {
    for (value, expected) in kinds_values() {
        assert_eq!(MemoryKind::from_limine(value), expected);
        assert_eq!(expected as u64, value);
    }
}

#[test]
fn unknown_memory_kind_treated_as_reserved() {
    for value in [8_u64, 9, 42, 255, u64::MAX] {
        assert_eq!(MemoryKind::from_limine(value), MemoryKind::Reserved);
    }
}

#[test]
fn usable_is_rounded_inward() {
    let input = [usable(0x20_1001, 0x3000)]; // spans 0x20_1001..0x20_4001
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(out.as_slice(), &[usable(0x20_2000, 0x2000)]);
}

#[test]
fn non_usable_is_rounded_outward() {
    let input = [r(0x1001, 0x1FFE, MemoryKind::Framebuffer)]; // 0x1001..0x2fff
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(
        out.as_slice(),
        &[r(0x1000, 0x2000, MemoryKind::Framebuffer)]
    );
}

#[test]
fn empty_after_inward_alignment_is_discarded() {
    let input = [usable(0x20_1001, 0x1FFE)]; // < one page once rounded inward
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert!(out.as_slice().is_empty());
}

#[test]
fn empty_region_is_discarded() {
    let input = [usable(0x2000, 0), reserved(0x3000, 0)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert!(out.as_slice().is_empty());
}

#[test]
fn merges_contiguous_same_kind() {
    let input = [usable(0x20_0000, 0x1000), usable(0x20_1000, 0x2000)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(out.as_slice(), &[usable(0x20_0000, 0x3000)]);
}

#[test]
fn does_not_merge_different_kinds() {
    let input = [usable(0x20_0000, 0x1000), reserved(0x20_1000, 0x1000)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(
        out.as_slice(),
        &[usable(0x20_0000, 0x1000), reserved(0x20_1000, 0x1000)]
    );
}

#[test]
fn sorts_output_deterministically() {
    let input = [
        reserved(0x20_3000, 0x1000),
        usable(0x20_0000, 0x1000),
        r(0x20_1000, 0x1000, MemoryKind::Framebuffer),
    ];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(
        out.as_slice(),
        &[
            usable(0x20_0000, 0x1000),
            r(0x20_1000, 0x1000, MemoryKind::Framebuffer),
            reserved(0x20_3000, 0x1000),
        ]
    );
}

#[test]
fn non_usable_overlaps_usable_non_usable_wins() {
    // Usable covers 0x20_0000..0x20_4000, reserved covers middle page.
    let input = [usable(0x20_0000, 0x4000), reserved(0x20_1000, 0x1000)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(
        out.as_slice(),
        &[
            usable(0x20_0000, 0x1000),
            reserved(0x20_1000, 0x1000),
            usable(0x20_2000, 0x2000),
        ]
    );
}

#[test]
fn non_usable_rounded_outward_cuts_usable() {
    // Usable is page-aligned. A misaligned non-usable region expands outward and
    // must carve the overlapping usable page(s).
    let input = [
        usable(0x20_0000, 0x4000),
        r(0x20_1001, 0x1, MemoryKind::AcpiNvs), // rounds outward to 0x20_1000..0x20_2000
    ];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(
        out.as_slice(),
        &[
            usable(0x20_0000, 0x1000),
            r(0x20_1000, 0x1000, MemoryKind::AcpiNvs),
            usable(0x20_2000, 0x2000),
        ]
    );
}

#[test]
fn non_usable_fully_covers_usable() {
    let input = [usable(0x20_1000, 0x1000), reserved(0x20_0000, 0x4000)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(out.as_slice(), &[reserved(0x20_0000, 0x4000)]);
}

#[test]
fn overlapping_non_usable_regions_are_merged() {
    let input = [
        reserved(0x20_1000, 0x2000),
        reserved(0x20_2000, 0x2000), // contiguous
        reserved(0x20_1000, 0x1000), // duplicate/overlap
    ];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(out.as_slice(), &[reserved(0x20_1000, 0x3000)]);
}

#[test]
fn first_mib_is_excluded_from_usable() {
    // Entirely below 1 MiB: discarded.
    let input = [usable(0x0000, 0x0008_0000)]; // 0..512 KiB
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert!(out.as_slice().is_empty());
}

#[test]
fn usable_region_crossing_first_mib_is_cut_above() {
    // Crosses 0x100000: part below 1 MiB is excluded, part above remains.
    let input = [usable(0x000E_0000, 0x0004_0000)]; // 0xE0000..0x120000
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(out.as_slice(), &[usable(0x0010_0000, 0x0002_0000)]);
}

#[test]
fn usable_region_ending_at_first_mib_is_excluded() {
    let input = [usable(0x0008_0000, 0x0008_0000)]; // 0x80000..0x100000
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert!(out.as_slice().is_empty());
}

#[test]
fn usable_region_starting_at_first_mib_is_kept() {
    let input = [usable(0x0010_0000, 0x0002_0000)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert_eq!(out.as_slice(), &[usable(0x0010_0000, 0x0002_0000)]);
}

#[test]
fn returns_error_when_exceeding_max_regions_without_truncation() {
    // Build many disjoint usable pages separated by reserved pages so neither
    // usable nor reserved ranges can merge. Start above the 1 MiB boundary.
    let mut input: Vec<MemoryRegion> = Vec::new();
    // 80 usable + 80 reserved interleaved = 160 disjoint regions after normalization.
    for i in 0..80u64 {
        let base = 0x20_0000 + i * 0x2000;
        input.push(usable(base, PAGE_SIZE));
        input.push(reserved(base + PAGE_SIZE, PAGE_SIZE));
    }
    let mut out = RegionBuf::new();
    let err = normalize(&input, &mut out).unwrap_err();
    assert_eq!(err, NormalizeError::TooManyRegions);
    // Buffer should not contain a silently truncated "successful" result; it
    // may contain partial data from the failing push, but the API signals error.
    // The important contract is the error, not silent success.
    assert!(out.len <= MAX_REGIONS);
}

#[test]
fn overflow_end_non_usable_is_not_discarded() {
    // Non-usable overflow must NOT be silently discarded. If it cannot be
    // represented/clamped to a page-aligned range, normalize must error.
    let input = [r(u64::MAX - 0x100, 0x200, MemoryKind::Reserved)];
    let mut out = RegionBuf::new();
    let err = normalize(&input, &mut out).unwrap_err();
    assert_eq!(err, NormalizeError::AddressOverflow);
}

#[test]
fn overflow_end_non_usable_clamps_and_cuts_usable() {
    // A non-usable overflowing region must still protect the top of memory.
    // base+len overflows (end not representable) but the clamped aligned end is.
    let max_aligned = (u64::MAX / PAGE_SIZE) * PAGE_SIZE;
    let top_page = max_aligned - PAGE_SIZE;
    let input = [
        usable(top_page - PAGE_SIZE, PAGE_SIZE * 2),
        r(max_aligned - 0x100, 0x300, MemoryKind::Reserved), // end overflows
    ];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    // The usable page at top_page must NOT survive because the reserved region
    // clamps to cover it.
    assert!(!out
        .as_slice()
        .iter()
        .any(|e| e.kind == MemoryKind::Usable && e.base >= top_page));
    assert!(out.as_slice().iter().any(|e| {
        e.kind == MemoryKind::Reserved && e.base <= top_page && e.end().unwrap() == max_aligned
    }));
}

#[test]
fn align_up_overflow_on_non_usable_is_clamped() {
    // raw_end is exactly representable but align_up(raw_end, PAGE_SIZE) overflows.
    let base = u64::MAX - 0x1FFF;
    let len = 0x1001; // end = u64::MAX - 0xFFE (not page aligned)
    let input = [r(base, len, MemoryKind::BadMemory)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    let expected_base = (base / PAGE_SIZE) * PAGE_SIZE;
    let expected_end = (u64::MAX / PAGE_SIZE) * PAGE_SIZE;
    assert_eq!(
        out.as_slice(),
        &[r(
            expected_base,
            expected_end - expected_base,
            MemoryKind::BadMemory
        )]
    );
}

#[test]
fn high_address_usable_inward_overflow_is_discarded() {
    let input = [usable(u64::MAX - 0x10, 0x20)];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    assert!(out.as_slice().is_empty());
}

fn lcg_next(state: &mut u64) -> u64 {
    // Deterministic LCG (Numerical Recipes constants).
    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
    *state
}

fn lcg_range(state: &mut u64, max: u64) -> u64 {
    if max == 0 {
        return 0;
    }
    lcg_next(state) % max
}

#[test]
fn property_normalize_matches_naive_page_model() {
    // No external crates: deterministic LCG. Compare normalize() to a naive
    // per-page model over a bounded window that crosses the 1 MiB boundary.
    const WINDOW_PAGES: usize = 96;
    const WINDOW_BASE: u64 = 0x000F_0000;
    const WINDOW_BYTES: u64 = WINDOW_PAGES as u64 * PAGE_SIZE;

    let mut state = 0xDEAD_BEEF_CAFE_BABEu64;
    for _case in 0..400 {
        let n = (lcg_range(&mut state, 10) + 1) as usize;
        let mut input: Vec<MemoryRegion> = Vec::new();
        for _ in 0..n {
            let kind = match lcg_range(&mut state, 6) {
                0 => MemoryKind::Usable,
                1 => MemoryKind::Reserved,
                2 => MemoryKind::AcpiReclaimable,
                3 => MemoryKind::BootloaderReclaimable,
                4 => MemoryKind::ExecutableAndModules,
                _ => MemoryKind::BadMemory,
            };
            let base_off = lcg_range(&mut state, WINDOW_BYTES + 0x3000) as i64 - 0x1000;
            let base = (WINDOW_BASE as i64 + base_off).max(0) as u64;
            let len = (lcg_range(&mut state, 6 * PAGE_SIZE) as u64).saturating_add(1);
            input.push(MemoryRegion::new(base, len, kind));
        }

        let mut out = RegionBuf::new();
        normalize(&input, &mut out).expect("normalize failed for bounded case");
        let entries = out.as_slice();

        // Sorted, aligned to 4 KiB.
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(e.base % PAGE_SIZE, 0, "unaligned base: {e:?}");
            assert_eq!(e.len % PAGE_SIZE, 0, "unaligned len: {e:?}");
            assert!(e.len > 0);
            assert!(e.end().is_some(), "overflow end: {e:?}");
            if i > 0 {
                assert!(entries[i - 1].base <= e.base, "not sorted: {:?}", entries);
            }
            // No usable page below 1 MiB.
            if e.kind == MemoryKind::Usable {
                assert!(e.base >= 0x0010_0000, "usable below 1MiB: {e:?}");
            }
        }

        // No overlap between usable and non-usable.
        for a in entries.iter().filter(|e| e.kind == MemoryKind::Usable) {
            for b in entries.iter().filter(|e| e.kind != MemoryKind::Usable) {
                let overlaps = a.base < b.end().unwrap() && b.base < a.end().unwrap();
                assert!(!overlaps, "usable overlaps non-usable: {a:?} {b:?}");
            }
        }

        // Compare against naive per-page model.
        let mut non_usable = [false; WINDOW_PAGES];
        let mut usable_map = [false; WINDOW_PAGES];
        for region in &input {
            let rbase = region.base;
            let Some(rend) = region.end() else {
                continue;
            };
            if region.kind == MemoryKind::Usable {
                let base = ((rbase + PAGE_SIZE - 1) / PAGE_SIZE) * PAGE_SIZE;
                let end = (rend / PAGE_SIZE) * PAGE_SIZE;
                let mut p = base;
                while p < end {
                    if p >= WINDOW_BASE && p < WINDOW_BASE + WINDOW_BYTES {
                        let idx = ((p - WINDOW_BASE) / PAGE_SIZE) as usize;
                        usable_map[idx] = true;
                    }
                    p += PAGE_SIZE;
                }
            } else {
                let base = (rbase / PAGE_SIZE) * PAGE_SIZE;
                let end = ((rend + PAGE_SIZE - 1) / PAGE_SIZE) * PAGE_SIZE;
                let mut p = base;
                while p < end {
                    if p >= WINDOW_BASE && p < WINDOW_BASE + WINDOW_BYTES {
                        let idx = ((p - WINDOW_BASE) / PAGE_SIZE) as usize;
                        non_usable[idx] = true;
                    }
                    p += PAGE_SIZE;
                }
            }
        }
        for i in 0..WINDOW_PAGES {
            let page = WINDOW_BASE + (i as u64) * PAGE_SIZE;
            let model_usable = usable_map[i] && !non_usable[i] && page >= 0x0010_0000;
            let actual_usable = entries
                .iter()
                .any(|e| e.kind == MemoryKind::Usable && e.base <= page && page < e.end().unwrap());
            assert_eq!(
                actual_usable, model_usable,
                "usable mismatch page {:#x} case {_case}",
                page
            );
            let model_non_usable = non_usable[i];
            let actual_non_usable = entries
                .iter()
                .any(|e| e.kind != MemoryKind::Usable && e.base <= page && page < e.end().unwrap());
            assert_eq!(
                actual_non_usable, model_non_usable,
                "non-usable mismatch page {:#x} case {_case}",
                page
            );
        }
    }
}

#[test]
fn normalize_real_qemu_memory_map() {
    // Real QEMU map (from M1 log), given as [start..end).
    let input = [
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
    normalize(&input, &mut out).unwrap();
    let usable_regions: Vec<MemoryRegion> = out
        .as_slice()
        .iter()
        .copied()
        .filter(|e| e.kind == MemoryKind::Usable)
        .collect();
    assert_eq!(
        usable_regions,
        vec![
            usable(0x0010_0000, 0x0FDF_0000), // 0x100000..0xfef0000
            usable(0x0FF4_2000, 0x0001_B000), // 0xff42000..0xff5d000
        ]
    );
}

#[test]
fn mixed_realistic_map() {
    // Mimics the shape from M1 QEMU log (simplified).
    let input = [
        r(
            0x0000_0000_0000_1000,
            0x0005_1000,
            MemoryKind::BootloaderReclaimable,
        ),
        r(0x0000_0000_0005_2000, 0x0004_D000, MemoryKind::Usable),
        r(0x0000_0000_0009_FC00, 0x0000_0400, MemoryKind::Reserved),
        r(0x0000_0000_0010_0000, 0x0FDF_0000, MemoryKind::Usable),
        r(
            0x0000_0000_0FEF_0000,
            0x0000_7000,
            MemoryKind::BootloaderReclaimable,
        ),
        r(
            0x0000_0000_0FEF_7000,
            0x0003_7000,
            MemoryKind::ExecutableAndModules,
        ),
        r(0x0000_0000_FD00_0000, 0x003E_8000, MemoryKind::Framebuffer),
    ];
    let mut out = RegionBuf::new();
    normalize(&input, &mut out).unwrap();
    let entries = out.as_slice();
    // All entries must be page-aligned.
    for e in entries {
        assert_eq!(e.base % PAGE_SIZE, 0, "base not aligned: {e:?}");
        assert_eq!(e.len % PAGE_SIZE, 0, "len not aligned: {e:?}");
        assert!(e.len > 0);
    }
    // No usable entry may overlap a non-usable entry.
    for (i, a) in entries.iter().enumerate() {
        for b in entries.iter().skip(i + 1) {
            let a_end = a.end().unwrap();
            let b_end = b.end().unwrap();
            let overlaps = a.base < b_end && b.base < a_end;
            if overlaps {
                // Only same-kind merged overlaps would appear, but merge should
                // have eliminated them; overlapping different kinds is forbidden.
                assert_eq!(
                    a.kind, b.kind,
                    "overlap between different kinds: {a:?} {b:?}"
                );
                panic!("unmerged overlap: {a:?} {b:?}");
            }
        }
    }
    // The 0x9FC00..0xA0000 reserved region (len 0x400) rounds outward to
    // 0x9F000..0xA0000 and must carve the usable region.
    assert!(entries
        .iter()
        .any(|e| { e.kind == MemoryKind::Reserved && e.base == 0x0009_F000 && e.len == 0x1000 }));
    // Usable below 1 MiB must be excluded (even though the raw map reported it).
    assert!(!entries
        .iter()
        .any(|e| e.kind == MemoryKind::Usable && e.base < 0x0010_0000));
    // Usable RAM at/above 1 MiB must be present.
    assert!(entries
        .iter()
        .any(|e| { e.kind == MemoryKind::Usable && e.base == 0x0010_0000 && e.len > 0x0F00_0000 }));
}
