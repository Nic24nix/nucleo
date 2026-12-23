//! Pure `x86_64` paging-planning primitives.
//!
//! This module never touches hardware and contains no `unsafe` code. It only
//! computes indices, entry bit patterns, PAT slot selection and the sequence of
//! table writes needed to map a physical range. The kernel supplies the actual
//! frame allocation and volatile reads/writes through the [`TableAccess`] and
//! [`OpSink`] traits, which are also trivial to mock in host tests.
//!
//! Base assumptions (documented, not modified here):
//! - 4-level paging, 48-bit canonical addresses, 4 KiB pages.
//! - 2 MiB large pages are optional and only used when both virtual and
//!   physical addresses are 2 MiB aligned. 1 GiB pages are deliberately not
//!   used in M3.
//! - `IA32_PAT` is read-only from this module's point of view: we select an
//!   already-programmed slot. There is no distinct PAT encoding for UC-; it
//!   uses the same `0x00` value as UC and is accepted as such.

pub use crate::memmap::PAGE_SIZE;

use crate::memmap::align_down;

/// Size of a 2 MiB large page.
pub const LARGE_PAGE_SIZE: u64 = 2 * 1024 * 1024;

/// Number of entries in each 4 KiB page table.
pub const ENTRIES_PER_TABLE: usize = 512;

/// Size of one PML4 slot (512 GiB). Used for the explicit MMIO window.
pub const WINDOW_SIZE: u64 = 1 << 39;

/// Virtual base of the higher-half kernel image (PML4 slot 511).
pub const KERNEL_IMAGE_VIRT_BASE: u64 = 0xFFFF_FFFF_8000_0000;

/// Lowest canonical upper-half address.
pub const CANONICAL_UPPER_BASE: u64 = 0xFFFF_8000_0000_0000;

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const WRITE_THROUGH: u64 = 1 << 3;
const CACHE_DISABLE: u64 = 1 << 4;
const HUGE_PAGE: u64 = 1 << 7;
const NX: u64 = 1 << 63;

const ADDR_MASK: u64 = 0x000f_ffff_ffff_f000;
const MAX_PHYS: u64 = 1 << 52;
const PAT_NORMAL_BIT: u32 = 7;
const PAT_HUGE_BIT: u32 = 12;

/// Page-table level in a 4-level walk.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Level {
    /// Top-level `PML4`.
    Pml4,
    /// `PDPT`, indexed by bits 39..47.
    Pdpt,
    /// `PD`, indexed by bits 30..38.
    Pd,
    /// `PT`, indexed by bits 21..29.
    Pt,
}

/// Leaf size chosen for a mapping.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Leaf {
    /// A single 4 KiB page.
    Page4K,
    /// A single 2 MiB page in the `PD`.
    Page2M,
}

/// Policy used by [`map_range`] when choosing leaf sizes.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PageSizePolicy {
    /// Always map with 4 KiB pages.
    Always4K,
    /// Use 2 MiB pages whenever alignment and remaining length allow it.
    Prefer2M,
}

/// Software view of the architectural flags of a leaf entry.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct PageFlags {
    /// Read/write (otherwise read-only).
    pub writable: bool,
    /// User accessible (otherwise supervisor only).
    pub user: bool,
    /// Page-level write-through (`PWT`).
    pub write_through: bool,
    /// Page-level cache disable (`PCD`).
    pub cache_disable: bool,
    /// Select `PAT` slot 4..7 instead of 0..3.
    pub pat: bool,
    /// No-execute (`NX`), requires `EFER.NXE` in the kernel.
    pub nx: bool,
    /// 2 MiB large page (`PS` in the `PD`).
    pub huge: bool,
}

impl PageFlags {
    /// Encodes the architectural bits, including the `P` bit.
    ///
    /// For 2 MiB leaves the `PAT` bit moves from bit 7 to bit 12 because bit 7
    /// is `PS`. Callers must not set [`Self::huge`] on intermediate tables.
    pub const fn bits(self) -> u64 {
        let mut bits = PRESENT;
        if self.writable {
            bits |= WRITABLE;
        }
        if self.user {
            bits |= USER;
        }
        if self.write_through {
            bits |= WRITE_THROUGH;
        }
        if self.cache_disable {
            bits |= CACHE_DISABLE;
        }
        if self.pat {
            let shift = if self.huge {
                PAT_HUGE_BIT
            } else {
                PAT_NORMAL_BIT
            };
            bits |= 1u64 << shift;
        }
        if self.huge {
            bits |= HUGE_PAGE;
        }
        if self.nx {
            bits |= NX;
        }
        bits
    }

    /// Flags for an intermediate table entry: present and writable, `NX` clear.
    pub const fn table(user: bool) -> Self {
        Self {
            writable: true,
            user,
            write_through: false,
            cache_disable: false,
            pat: false,
            nx: false,
            huge: false,
        }
    }
}

/// Memory type encoded in one `IA32_PAT` slot.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PatMemoryType {
    /// Uncacheable. `UC-` has no separate PAT encoding and matches this value.
    Uncacheable,
    /// Write-combining.
    WriteCombining,
    /// Write-through.
    WriteThrough,
    /// Write-protect.
    WriteProtect,
    /// Write-back.
    WriteBack,
    /// Reserved or unknown encoding.
    Reserved,
}

/// Decodes one 8-bit `IA32_PAT` slot.
pub const fn pat_type(raw: u8) -> PatMemoryType {
    match raw {
        0x00 => PatMemoryType::Uncacheable,
        0x01 => PatMemoryType::WriteThrough,
        0x04 => PatMemoryType::WriteCombining,
        0x05 => PatMemoryType::WriteProtect,
        0x06 => PatMemoryType::WriteBack,
        _ => PatMemoryType::Reserved,
    }
}

/// `PWT`/`PCD`/`PAT` bits selecting one of the eight `IA32_PAT` slots.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PatBits {
    /// `PWT` (PAT index bit 0).
    pub write_through: bool,
    /// `PCD` (PAT index bit 1).
    pub cache_disable: bool,
    /// `PAT` (PAT index bit 2).
    pub pat: bool,
}

impl PatBits {
    /// Converts a slot number `0..=7` into its three page-table bits.
    pub const fn from_slot(slot: u8) -> Self {
        let slot = slot & 0x7;
        Self {
            write_through: slot & 1 != 0,
            cache_disable: slot & 2 != 0,
            pat: slot & 4 != 0,
        }
    }
}

/// Finds the first `IA32_PAT` slot whose type is `wanted`.
///
/// Returns `None` when no slot has that type; the kernel must then fail loudly
/// instead of guessing a cache mode.
pub fn pat_bits_for(pat_msr: u64, wanted: PatMemoryType) -> Option<PatBits> {
    (0..8).find_map(|slot| {
        let raw = ((pat_msr >> (slot * 8)) & 0xff) as u8;
        (pat_type(raw) == wanted).then_some(PatBits::from_slot(slot))
    })
}

/// Errors returned by the planner.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum MapError {
    /// An address calculation overflowed.
    Overflow,
    /// A zero-length range was requested.
    EmptyRange,
    /// A virtual address was outside the two canonical 48-bit halves.
    NonCanonical,
    /// Virtual or physical address was not sufficiently aligned.
    Unaligned,
    /// A physical address exceeded the 52-bit architectural limit.
    PhysicalAddressTooLarge,
    /// A large page was requested at an unsupported level.
    InvalidHugePage,
    /// An existing entry conflicts with the requested mapping.
    Conflict,
    /// The frame allocator could not supply a table frame.
    NoFrame,
    /// The operation buffer was too small.
    TooManyOps,
}

/// A single deferred table write, to be applied by the kernel.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum MapOp {
    /// Zero a freshly allocated 4 KiB table frame.
    ZeroTable {
        /// Physical address of the frame.
        phys: u64,
    },
    /// Write one 64-bit entry.
    Write {
        /// Physical address of the containing table.
        table_phys: u64,
        /// Entry index within that table.
        index: usize,
        /// Encoded entry value.
        value: u64,
    },
}

/// Fixed-capacity buffer of deferred operations (no allocation involved).
#[derive(Clone, Debug)]
pub struct OpBuf {
    ops: [MapOp; MAX_OPS_PER_PAGE],
    len: usize,
}

/// Maximum number of operations emitted for a single page mapping.
pub const MAX_OPS_PER_PAGE: usize = 8;

impl OpBuf {
    /// Creates an empty buffer.
    pub const fn new() -> Self {
        Self {
            ops: [MapOp::ZeroTable { phys: 0 }; MAX_OPS_PER_PAGE],
            len: 0,
        }
    }

    /// Appends an operation.
    pub fn push(&mut self, op: MapOp) -> Result<(), MapError> {
        if self.len >= self.ops.len() {
            return Err(MapError::TooManyOps);
        }
        self.ops[self.len] = op;
        self.len += 1;
        Ok(())
    }

    /// Returns the valid operations in insertion order.
    pub fn as_slice(&self) -> &[MapOp] {
        &self.ops[..self.len]
    }

    /// Empties the buffer without dropping its storage.
    pub fn clear(&mut self) {
        self.len = 0;
    }
}

impl Default for OpBuf {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads existing table entries and allocates new table frames.
pub trait TableAccess {
    /// Returns the raw entry at `table_phys[index]`, or `0` when absent.
    fn read_entry(&self, table_phys: u64, index: usize) -> u64;

    /// Allocates a 4 KiB physical frame for a new table.
    fn alloc_table(&mut self) -> Option<u64>;
}

/// Applies deferred table operations to real (or mock) memory.
pub trait OpSink {
    /// Applies `ops` in order.
    fn apply(&mut self, ops: &[MapOp]);
}

/// Description of a single leaf mapping.
#[derive(Copy, Clone, Debug)]
pub struct PageMapping {
    /// Physical address of the root `PML4`.
    pub root_phys: u64,
    /// Virtual address to map.
    pub va: u64,
    /// Physical address to map.
    pub pa: u64,
    /// Leaf flags.
    pub flags: PageFlags,
    /// Leaf size.
    pub leaf: Leaf,
}

/// Description of a range mapping.
#[derive(Copy, Clone, Debug)]
pub struct MapRequest {
    /// Physical address of the root `PML4`.
    pub root_phys: u64,
    /// First virtual address.
    pub va: u64,
    /// First physical address.
    pub pa: u64,
    /// Length in bytes.
    pub len: u64,
    /// Leaf flags (identical for every page in the range).
    pub flags: PageFlags,
    /// Leaf-size policy.
    pub policy: PageSizePolicy,
}

/// A physical range used when checking HHDM/MMIO window collisions.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PhysRange {
    /// Physical base address.
    pub base: u64,
    /// Length in bytes.
    pub len: u64,
}

impl PhysRange {
    /// Creates a range.
    pub const fn new(base: u64, len: u64) -> Self {
        Self { base, len }
    }

    /// Exclusive end address, or `None` on overflow.
    pub const fn end(self) -> Option<u64> {
        self.base.checked_add(self.len)
    }
}

/// Whether `va` is in one of the two canonical 48-bit halves.
pub const fn is_canonical(va: u64) -> bool {
    va <= 0x0000_7fff_ffff_ffff || va >= CANONICAL_UPPER_BASE
}

/// `PML4` index for `va`.
pub const fn pml4_index(va: u64) -> usize {
    ((va >> 39) & 0x1ff) as usize
}

/// `PDPT` index for `va`.
pub const fn pdpt_index(va: u64) -> usize {
    ((va >> 30) & 0x1ff) as usize
}

/// `PD` index for `va`.
pub const fn pd_index(va: u64) -> usize {
    ((va >> 21) & 0x1ff) as usize
}

/// `PT` index for `va`.
pub const fn pt_index(va: u64) -> usize {
    ((va >> 12) & 0x1ff) as usize
}

/// Encodes a leaf or table entry, validating physical alignment.
pub fn entry_bits(phys: u64, flags: PageFlags, level: Level) -> Option<u64> {
    if phys >= MAX_PHYS {
        return None;
    }
    if flags.huge && level != Level::Pd {
        return None;
    }
    let align = if flags.huge {
        LARGE_PAGE_SIZE
    } else {
        PAGE_SIZE
    };
    if phys & (align - 1) != 0 {
        return None;
    }
    Some(phys | flags.bits())
}

/// Encodes an intermediate table entry pointing to `phys`.
pub fn table_entry(phys: u64, user: bool) -> Option<u64> {
    entry_bits(phys, PageFlags::table(user), Level::Pml4)
}

/// Whether a 2 MiB leaf may cover the next `remaining` bytes.
pub const fn can_use_huge_page(va: u64, pa: u64, remaining: u64) -> bool {
    va & (LARGE_PAGE_SIZE - 1) == 0
        && pa & (LARGE_PAGE_SIZE - 1) == 0
        && remaining >= LARGE_PAGE_SIZE
}

/// Finds a non-overlapping 512 GiB MMIO window above the HHDM.
///
/// `hhdm_ranges` are the physical ranges the bootloader maps into the HHDM.
/// The search starts at `preferred`, advances one PML4 slot at a time and never
/// reaches into the higher-half kernel image.
pub fn find_mmio_window(
    hhdm_offset: u64,
    hhdm_ranges: &[PhysRange],
    preferred: u64,
) -> Option<u64> {
    let mut candidate = align_down(preferred, WINDOW_SIZE);
    if candidate < CANONICAL_UPPER_BASE {
        candidate = CANONICAL_UPPER_BASE;
    }

    loop {
        let end = candidate.checked_add(WINDOW_SIZE)?;
        if end > KERNEL_IMAGE_VIRT_BASE {
            return None;
        }
        let mut overlaps = false;
        for range in hhdm_ranges {
            let mapped_base = hhdm_offset.checked_add(range.base)?;
            let mapped_end = mapped_base.checked_add(range.len)?;
            if mapped_base < end && mapped_end > candidate {
                overlaps = true;
                break;
            }
        }
        if !overlaps {
            return Some(candidate);
        }
        candidate = candidate.checked_add(WINDOW_SIZE)?;
    }
}

fn apply_and_clear<S: OpSink>(ops: &mut OpBuf, sink: &mut S) {
    sink.apply(ops.as_slice());
    ops.clear();
}

fn ensure_child<A: TableAccess, S: OpSink>(
    table_phys: u64,
    index: usize,
    user: bool,
    access: &mut A,
    sink: &mut S,
    ops: &mut OpBuf,
) -> Result<u64, MapError> {
    let existing = access.read_entry(table_phys, index);
    if existing & PRESENT != 0 {
        if existing & HUGE_PAGE != 0 {
            return Err(MapError::Conflict);
        }
        let child = existing & ADDR_MASK;
        if child == 0 {
            return Err(MapError::Conflict);
        }
        return Ok(child);
    }

    let child = access.alloc_table().ok_or(MapError::NoFrame)?;
    if child >= MAX_PHYS || child & (PAGE_SIZE - 1) != 0 {
        return Err(MapError::PhysicalAddressTooLarge);
    }
    ops.push(MapOp::ZeroTable { phys: child })?;
    let value = table_entry(child, user).ok_or(MapError::PhysicalAddressTooLarge)?;
    ops.push(MapOp::Write {
        table_phys,
        index,
        value,
    })?;
    apply_and_clear(ops, sink);
    Ok(child)
}

/// Maps one leaf page, allocating intermediate tables as needed.
pub fn map_page<A: TableAccess, S: OpSink>(
    mapping: PageMapping,
    access: &mut A,
    sink: &mut S,
    ops: &mut OpBuf,
) -> Result<(), MapError> {
    if !is_canonical(mapping.va) {
        return Err(MapError::NonCanonical);
    }
    let huge = mapping.leaf == Leaf::Page2M;
    let align = if huge { LARGE_PAGE_SIZE } else { PAGE_SIZE };
    if mapping.va & (align - 1) != 0 || mapping.pa & (align - 1) != 0 {
        return Err(MapError::Unaligned);
    }

    let leaf_flags = PageFlags {
        huge,
        ..mapping.flags
    };
    let leaf_level = if huge { Level::Pd } else { Level::Pt };
    let value =
        entry_bits(mapping.pa, leaf_flags, leaf_level).ok_or(MapError::PhysicalAddressTooLarge)?;

    let i3 = pml4_index(mapping.va);
    let pdpt = ensure_child(mapping.root_phys, i3, mapping.flags.user, access, sink, ops)?;
    let i2 = pdpt_index(mapping.va);
    let pd = ensure_child(pdpt, i2, mapping.flags.user, access, sink, ops)?;
    let i1 = pd_index(mapping.va);

    if huge {
        let existing = access.read_entry(pd, i1);
        if existing & PRESENT != 0 {
            if existing & HUGE_PAGE == 0 {
                return Err(MapError::Conflict);
            }
            let mask = ADDR_MASK & !(LARGE_PAGE_SIZE - 1);
            if existing & mask != value & mask {
                return Err(MapError::Conflict);
            }
            return Ok(());
        }
        ops.push(MapOp::Write {
            table_phys: pd,
            index: i1,
            value,
        })?;
        apply_and_clear(ops, sink);
        return Ok(());
    }

    let pt = ensure_child(pd, i1, mapping.flags.user, access, sink, ops)?;
    let i0 = pt_index(mapping.va);
    let existing = access.read_entry(pt, i0);
    if existing & PRESENT != 0 {
        if existing != value {
            return Err(MapError::Conflict);
        }
        return Ok(());
    }
    ops.push(MapOp::Write {
        table_phys: pt,
        index: i0,
        value,
    })?;
    apply_and_clear(ops, sink);
    Ok(())
}

/// Maps a contiguous physical range, returning the number of leaf mappings.
pub fn map_range<A: TableAccess, S: OpSink>(
    request: MapRequest,
    access: &mut A,
    sink: &mut S,
) -> Result<usize, MapError> {
    if request.len == 0 {
        return Err(MapError::EmptyRange);
    }
    if !is_canonical(request.va) {
        return Err(MapError::NonCanonical);
    }
    if request.va & (PAGE_SIZE - 1) != 0 || request.pa & (PAGE_SIZE - 1) != 0 {
        return Err(MapError::Unaligned);
    }
    let va_end = request
        .va
        .checked_add(request.len)
        .ok_or(MapError::Overflow)?;
    let pa_end = request
        .pa
        .checked_add(request.len)
        .ok_or(MapError::Overflow)?;
    if pa_end > MAX_PHYS {
        return Err(MapError::Overflow);
    }
    if request.va < CANONICAL_UPPER_BASE && va_end > CANONICAL_UPPER_BASE {
        return Err(MapError::NonCanonical);
    }

    let mut ops = OpBuf::new();
    let mut offset = 0u64;
    let mut mappings = 0usize;
    while offset < request.len {
        let va = request.va + offset;
        let pa = request.pa + offset;
        let remaining = request.len - offset;
        let (leaf, step) = match request.policy {
            PageSizePolicy::Always4K => (Leaf::Page4K, PAGE_SIZE),
            PageSizePolicy::Prefer2M if can_use_huge_page(va, pa, remaining) => {
                (Leaf::Page2M, LARGE_PAGE_SIZE)
            }
            PageSizePolicy::Prefer2M => (Leaf::Page4K, PAGE_SIZE),
        };
        map_page(
            PageMapping {
                root_phys: request.root_phys,
                va,
                pa,
                flags: request.flags,
                leaf,
            },
            access,
            sink,
            &mut ops,
        )?;
        mappings += 1;
        offset = offset.checked_add(step).ok_or(MapError::Overflow)?;
    }
    Ok(mappings)
}
