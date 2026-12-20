//! Bootloader memory-map normalization.
//!
//! Normalizes raw Limine memory-map entries into a deterministic, page-aligned
//! list suitable for the physical memory manager.
//!
//! Rules:
//! - [`MemoryKind::Usable`] regions are rounded *inward* to 4 KiB boundaries.
//! - All other regions are rounded *outward* to 4 KiB boundaries.
//! - Unknown Limine type values are treated as [`MemoryKind::Reserved`].
//! - Empty/overflowing results are discarded.
//! - Regions are sorted and merged when contiguous/overlapping and of the same kind.
//! - Non-usable regions take precedence over usable regions on overlap: usable
//!   regions are cut around non-usable regions (after alignment).

/// 4 KiB page size used for PMM alignment.
pub const PAGE_SIZE: u64 = 4096;

/// Physical address of the 1 MiB boundary (1024 * 1024).
pub const FIRST_MIB: u64 = 0x0010_0000;

/// Block size used by the buddy PMM; 8 MiB (order 11).
pub const MAX_BLOCK_SIZE: u64 = 0x80_0000;

/// Maximum number of normalized regions produced.
pub const MAX_REGIONS: usize = 128;

/// Memory region kind, 1:1 with Limine Base Revision 3 memmap entry types.
///
/// Unknown values must be treated as [`Self::Reserved`] (see [`MemoryKind::from_limine`]).
#[repr(u64)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum MemoryKind {
    /// Free RAM usable by the PMM. (Limine type 0)
    Usable = 0,
    /// Reserved; never allocate. (Limine type 1)
    Reserved = 1,
    /// ACPI tables reclaimable after parsing. (Limine type 2)
    AcpiReclaimable = 2,
    /// ACPI NVS; never allocate. (Limine type 3)
    AcpiNvs = 3,
    /// Bad memory; never allocate or map. (Limine type 4)
    BadMemory = 4,
    /// Bootloader structures; reclaimable under M2 rules. (Limine type 5)
    BootloaderReclaimable = 5,
    /// Kernel image / boot modules. (Limine type 6)
    ExecutableAndModules = 6,
    /// Linear framebuffer memory. (Limine type 7)
    Framebuffer = 7,
}

impl MemoryKind {
    /// Converts a raw Limine memmap type value.
    ///
    /// Any value not defined by the Limine Base Revision 3 contract is treated
    /// as [`Self::Reserved`].
    pub const fn from_limine(value: u64) -> Self {
        match value {
            0 => Self::Usable,
            1 => Self::Reserved,
            2 => Self::AcpiReclaimable,
            3 => Self::AcpiNvs,
            4 => Self::BadMemory,
            5 => Self::BootloaderReclaimable,
            6 => Self::ExecutableAndModules,
            7 => Self::Framebuffer,
            _ => Self::Reserved,
        }
    }

    /// Returns `true` if this kind represents ordinary usable RAM.
    pub const fn is_usable(self) -> bool {
        matches!(self, Self::Usable)
    }
}

/// A physical memory region.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct MemoryRegion {
    /// Physical base address (byte).
    pub base: u64,
    /// Length in bytes.
    pub len: u64,
    /// Region classification.
    pub kind: MemoryKind,
}

impl MemoryRegion {
    /// Creates a new region.
    pub const fn new(base: u64, len: u64, kind: MemoryKind) -> Self {
        Self { base, len, kind }
    }

    /// Returns the exclusive end address, or `None` on overflow.
    pub const fn end(&self) -> Option<u64> {
        self.base.checked_add(self.len)
    }

    /// Returns `true` if the region is empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Fixed-capacity output buffer for normalized regions.
#[derive(Clone, Debug)]
pub struct RegionBuf {
    /// Storage for normalized entries.
    pub entries: [MemoryRegion; MAX_REGIONS],
    /// Number of valid entries in [`Self::entries`].
    pub len: usize,
}

impl RegionBuf {
    /// Creates an empty buffer.
    pub const fn new() -> Self {
        Self {
            entries: [MemoryRegion::new(0, 0, MemoryKind::Reserved); MAX_REGIONS],
            len: 0,
        }
    }

    /// Returns the valid normalized entries.
    pub fn as_slice(&self) -> &[MemoryRegion] {
        &self.entries[..self.len]
    }

    /// Clears the buffer.
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Pushes a region into the buffer (skips empty regions).
    pub fn push(&mut self, region: MemoryRegion) -> Result<(), NormalizeError> {
        if region.is_empty() {
            return Ok(());
        }
        if self.len >= MAX_REGIONS {
            return Err(NormalizeError::TooManyRegions);
        }
        self.entries[self.len] = region;
        self.len += 1;
        Ok(())
    }
}

impl Default for RegionBuf {
    fn default() -> Self {
        Self::new()
    }
}

/// Errors returned by [`normalize`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum NormalizeError {
    /// The normalized output would exceed [`MAX_REGIONS`].
    TooManyRegions,
    /// A non-usable region overflowed and cannot be safely represented/clamped.
    AddressOverflow,
}

/// Normalizes a bootloader memory map into `out`.
///
/// See module documentation for the full rule set.
pub fn normalize(input: &[MemoryRegion], out: &mut RegionBuf) -> Result<(), NormalizeError> {
    out.clear();

    // Collect aligned non-usable regions (rounded outward).
    let mut non_usable: RegionBuf = RegionBuf::new();
    for &region in input.iter() {
        if region.kind.is_usable() {
            continue;
        }
        if let Some(aligned) = align_outward(region)? {
            non_usable.push(aligned)?;
        }
    }
    sort_and_merge(&mut non_usable)?;

    // Collect aligned usable regions (rounded inward), then subtract non-usable
    // and the first MiB (reserved/BIOS/bootloader area, never handed to PMM).
    let mut usable: RegionBuf = RegionBuf::new();
    for &region in input.iter() {
        if !region.kind.is_usable() {
            continue;
        }
        let Some(aligned) = align_inward(region) else {
            continue;
        };
        let Some(above_first_mib) = cut_below_first_mib(aligned) else {
            continue;
        };
        subtract_non_usable(above_first_mib, non_usable.as_slice(), &mut usable)?;
    }
    sort_and_merge(&mut usable)?;

    // Emit a single merged view: non-usable first-class, then usable holes already cut.
    // We produce a deterministic list containing both, sorted and merged by kind.
    out.clear();
    for &region in non_usable.as_slice() {
        out.push(region)?;
    }
    for &region in usable.as_slice() {
        out.push(region)?;
    }
    sort_and_merge(out)?;
    Ok(())
}

fn align_inward(region: MemoryRegion) -> Option<MemoryRegion> {
    // Usable regions with overflow are discarded (cannot be trusted).
    let end = region.end()?;
    let base = align_up(region.base, PAGE_SIZE)?;
    let end = align_down(end, PAGE_SIZE);
    if end <= base {
        return None;
    }
    Some(MemoryRegion::new(base, end - base, region.kind))
}

fn align_outward(region: MemoryRegion) -> Result<Option<MemoryRegion>, NormalizeError> {
    // Non-usable regions must never be discarded on overflow: clamp to the
    // highest aligned address so the protected range is not lost. If the
    // clamped range cannot be represented, return an error (never silent drop).
    let base = align_down(region.base, PAGE_SIZE);
    let raw_end = region.end().unwrap_or(u64::MAX);
    let end = match align_up(raw_end, PAGE_SIZE) {
        Some(e) => e,
        None => align_down(u64::MAX, PAGE_SIZE),
    };
    if end <= base {
        // Original region extended into non-representable space but clamping
        // produced no representable page-aligned range (e.g. base is already at
        // max aligned boundary). Dropping would lose protection: signal error.
        if raw_end == u64::MAX {
            return Err(NormalizeError::AddressOverflow);
        }
        return Ok(None);
    }
    Ok(Some(MemoryRegion::new(base, end - base, region.kind)))
}

fn cut_below_first_mib(region: MemoryRegion) -> Option<MemoryRegion> {
    let end = region.end()?;
    let base = core::cmp::max(region.base, FIRST_MIB);
    if end <= base {
        return None;
    }
    Some(MemoryRegion::new(base, end - base, region.kind))
}

fn subtract_non_usable(
    usable: MemoryRegion,
    non_usable: &[MemoryRegion],
    out: &mut RegionBuf,
) -> Result<(), NormalizeError> {
    let mut cursor = usable.base;
    let Some(usable_end) = usable.end() else {
        return Ok(());
    };

    for &hole in non_usable {
        let hole_start = hole.base;
        let Some(hole_end) = hole.end() else {
            continue;
        };
        if hole_end <= cursor {
            continue;
        }
        if hole_start >= usable_end {
            break;
        }
        if hole_start > cursor {
            let keep_end = core::cmp::min(hole_start, usable_end);
            if keep_end > cursor {
                out.push(MemoryRegion::new(
                    cursor,
                    keep_end - cursor,
                    MemoryKind::Usable,
                ))?;
            }
        }
        if hole_end >= usable_end {
            return Ok(());
        }
        cursor = core::cmp::max(cursor, hole_end);
    }

    if cursor < usable_end {
        out.push(MemoryRegion::new(
            cursor,
            usable_end - cursor,
            MemoryKind::Usable,
        ))?;
    }
    Ok(())
}

fn sort_and_merge(buf: &mut RegionBuf) -> Result<(), NormalizeError> {
    // Insertion sort (small N, no alloc).
    let n = buf.len;
    for i in 1..n {
        let key = buf.entries[i];
        let mut j = i;
        while j > 0 && region_cmp(&buf.entries[j - 1], &key).is_gt() {
            buf.entries[j] = buf.entries[j - 1];
            j -= 1;
        }
        buf.entries[j] = key;
    }

    // Merge contiguous/overlapping regions of the same kind.
    if n == 0 {
        return Ok(());
    }
    let mut write: usize = 0;
    for read in 1..n {
        let current = buf.entries[write];
        let next = buf.entries[read];
        if can_merge(current, next) {
            let merged_end = max_end(current, next);
            let new_len = merged_end.saturating_sub(current.base);
            buf.entries[write] = MemoryRegion::new(current.base, new_len, current.kind);
        } else {
            write += 1;
            buf.entries[write] = next;
        }
    }
    buf.len = write + 1;
    Ok(())
}

fn can_merge(a: MemoryRegion, b: MemoryRegion) -> bool {
    if a.kind != b.kind {
        return false;
    }
    let Some(a_end) = a.end() else {
        return false;
    };
    // Contiguous or overlapping.
    b.base <= a_end
}

fn max_end(a: MemoryRegion, b: MemoryRegion) -> u64 {
    let a_end = a.end().unwrap_or(u64::MAX);
    let b_end = b.end().unwrap_or(u64::MAX);
    if a_end >= b_end {
        a_end
    } else {
        b_end
    }
}

fn region_cmp(a: &MemoryRegion, b: &MemoryRegion) -> core::cmp::Ordering {
    match a.base.cmp(&b.base) {
        core::cmp::Ordering::Equal => {}
        other => return other,
    }
    let a_end = a.end().unwrap_or(u64::MAX);
    let b_end = b.end().unwrap_or(u64::MAX);
    match a_end.cmp(&b_end) {
        core::cmp::Ordering::Equal => {}
        other => return other,
    }
    (a.kind as u64).cmp(&(b.kind as u64))
}

/// Bitmask alignment for power-of-two alignments; no panics.
/// Equivalent to `value & ! (align - 1)` for `align` being a power of two.
pub const fn align_down(value: u64, align: u64) -> u64 {
    value & !align.wrapping_sub(1)
}

/// No panics: uses checked/saturating arithmetic.
/// Returns `None` if `value + mask` wraps.
pub const fn align_up(value: u64, align: u64) -> Option<u64> {
    let mask = align.wrapping_sub(1);
    match value.checked_add(mask) {
        Some(v) => Some(v & !mask),
        None => None,
    }
}
