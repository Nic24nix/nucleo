//! Physical memory buddy allocator (orders 0..=11).
//!
//! Pure bitmap-based allocator. No unsafe code, no heap, no dependencies.
//! The caller provides metadata storage (`&mut [u64]`) sized via
//! [`metadata_word_count`].
//!
//! `alloc` scans free bitmaps linearly: worst case O(span_frames / 2^order) probes plus O(MAX_ORDER) splitting work.
//! `free` walks at most MAX_ORDER levels and checks up to 2^MAX_ORDER frame bits; it is linear, not logarithmic.
//! Neither operation is logarithmic in the managed frame count.

use crate::memmap::{MemoryRegion, PAGE_SIZE as MEMMAP_PAGE_SIZE};

/// Page size (4 KiB).
pub const PAGE_SIZE: u64 = MEMMAP_PAGE_SIZE;
/// Minimum buddy order (order 0 = 4 KiB).
pub const MIN_ORDER: usize = 0;
/// Maximum buddy order (order 11 = 8 MiB).
pub const MAX_ORDER: usize = 11;
/// Number of supported orders.
pub const ORDER_COUNT: usize = MAX_ORDER + 1;
/// Maximum block size (order 11).
pub const MAX_BLOCK_SIZE: u64 = PAGE_SIZE << MAX_ORDER;
/// First MiB boundary; frames below this are never free.
pub const FIRST_MIB: u64 = 0x0010_0000;

/// Buddy allocator errors.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum BuddyError {
    /// Requested order is outside `0..=MAX_ORDER`.
    InvalidOrder,
    /// Address is not aligned to the requested block size.
    Unaligned,
    /// Address/order is outside the managed range.
    OutOfRange,
    /// Block is already free (double free).
    DoubleFree,
    /// Block was never allocated as a whole at this order.
    NotAllocated,
}

/// Buddy allocator over a caller-provided metadata buffer.
///
/// Layout in `storage` (u64 bitmaps, each `words_per` words):
/// - order 0..=MAX_ORDER: `free` bitmaps (bit per frame index)
/// - order 0..=MAX_ORDER: `alloc` bitmaps (bit per allocated whole block start)
/// - 1 bitmap: `managed` (bit per order-0 frame present in managed usable memory)
///
/// Frame indices are relative to `base`.
pub struct BuddyAllocator<'a> {
    storage: &'a mut [u64],
    base: u64,
    span_frames: usize,
    free_counts: [usize; ORDER_COUNT],
    total_free_frames: usize,
    total_managed_frames: usize,
}

impl<'a> BuddyAllocator<'a> {
    /// Creates a new buddy allocator using `storage` for metadata.
    ///
    /// The allocator starts empty (no managed/free frames). Call
    /// [`Self::add_usable_region`] to add regions.
    ///
    /// If `storage` is too small, `base` is not page-aligned, or `span_frames`
    /// is zero, an empty allocator is returned.
    pub fn new(storage: &'a mut [u64], base: u64, span_frames: usize) -> Self {
        let words_per = words_for_bits(span_frames);
        let total_words = words_per.saturating_mul(ORDER_COUNT.saturating_mul(2).saturating_add(1));
        if storage.len() < total_words || !is_aligned_u64(base, PAGE_SIZE) || span_frames == 0 {
            let empty: &mut [u64] = &mut [];
            return Self {
                storage: empty,
                base,
                span_frames: 0,
                free_counts: [0; ORDER_COUNT],
                total_free_frames: 0,
                total_managed_frames: 0,
            };
        }
        for w in storage.iter_mut() {
            *w = 0;
        }
        let (usable, _) = storage.split_at_mut(total_words);
        Self {
            storage: usable,
            base,
            span_frames,
            free_counts: [0; ORDER_COUNT],
            total_free_frames: 0,
            total_managed_frames: 0,
        }
    }

    /// Returns managed base address.
    pub fn base(&self) -> u64 {
        self.base
    }

    /// Returns total managed frames (4 KiB) across all added regions.
    pub fn total_managed_frames(&self) -> usize {
        self.total_managed_frames
    }

    /// Returns currently free frames (4 KiB).
    pub fn free_frames(&self) -> usize {
        self.total_free_frames
    }

    /// Returns free block count for `order`.
    pub fn free_blocks(&self, order: usize) -> usize {
        if order > MAX_ORDER {
            return 0;
        }
        self.free_counts[order]
    }

    /// Adds a usable physical region. Regions below 1 MiB are excluded/cut.
    ///
    /// The region is clipped to the allocator span `[base, base + span_frames*PAGE_SIZE)`.
    /// Unaligned bounds are rounded inward (`base` up, `end` down). Frames already
    /// managed are ignored, so overlapping regions never double-count free frames.
    pub fn add_usable_region(&mut self, base: u64, len: u64) {
        let Some(end) = base.checked_add(len) else {
            return;
        };
        let start = core::cmp::max(base, FIRST_MIB);
        if end <= start || self.span_frames == 0 {
            return;
        }
        let start = align_up_u64(start, PAGE_SIZE);
        let end = align_down_u64(end, PAGE_SIZE);
        if end <= start {
            return;
        }
        self.add_aligned_range(start, end);
    }

    fn add_aligned_range(&mut self, mut start: u64, end: u64) {
        while start < end {
            let remaining = end - start;
            let Some(rel) = start.checked_sub(self.base) else {
                start = match start.checked_add(PAGE_SIZE) {
                    Some(v) => v,
                    None => return,
                };
                continue;
            };
            if !is_aligned_u64(rel, PAGE_SIZE) {
                start = match start.checked_add(PAGE_SIZE) {
                    Some(v) => v,
                    None => return,
                };
                continue;
            }
            let frame_idx = (rel / PAGE_SIZE) as usize;
            if frame_idx >= self.span_frames {
                return;
            }

            let mut order = MAX_ORDER;
            let mut chosen: Option<usize> = None;
            loop {
                let block_frames = 1usize << order;
                let block_bytes = PAGE_SIZE << order;
                let aligned = frame_idx.is_multiple_of(block_frames);
                let fits = remaining >= block_bytes;
                let in_span = frame_idx + block_frames <= self.span_frames;
                let unmanaged = self.block_is_unmanaged(frame_idx, block_frames);
                if aligned && fits && in_span && unmanaged {
                    chosen = Some(order);
                    break;
                }
                if order == 0 {
                    break;
                }
                order -= 1;
            }

            let Some(order) = chosen else {
                start = match start.checked_add(PAGE_SIZE) {
                    Some(v) => v,
                    None => return,
                };
                continue;
            };

            let block_frames = 1usize << order;
            if !self.get_free(order, frame_idx) && !self.get_alloc(order, frame_idx) {
                self.set_free(order, frame_idx, true);
                self.free_counts[order] += 1;
                self.total_free_frames += block_frames;
                self.total_managed_frames += block_frames;
                self.set_managed_range(frame_idx, block_frames, true);
            }
            start = match start.checked_add(PAGE_SIZE << order) {
                Some(v) => v,
                None => return,
            };
        }
    }

    /// Allocates one block of `order`.
    ///
    /// Returns the physical address of the block on success.
    pub fn alloc(&mut self, order: usize) -> Option<u64> {
        if order > MAX_ORDER || self.span_frames == 0 {
            return None;
        }
        let addr = self.alloc_inner(order)?;
        let rel = addr.checked_sub(self.base)?;
        let frame_idx = (rel / PAGE_SIZE) as usize;
        self.set_alloc(order, frame_idx, true);
        Some(addr)
    }

    fn alloc_inner(&mut self, order: usize) -> Option<u64> {
        let blocks = self.block_count(order);
        let mut idx = 0usize;
        while idx < blocks {
            let frame_idx = idx * (1usize << order);
            if frame_idx >= self.span_frames {
                break;
            }
            if self.get_free(order, frame_idx) {
                self.set_free(order, frame_idx, false);
                self.free_counts[order] -= 1;
                self.total_free_frames -= 1usize << order;
                let addr = self.base.checked_add((frame_idx as u64) * PAGE_SIZE)?;
                return Some(addr);
            }
            idx += 1;
        }

        if order == MAX_ORDER {
            return None;
        }
        let large = self.alloc_inner(order + 1)?;
        let rel = large.checked_sub(self.base)?;
        let frame_idx = (rel / PAGE_SIZE) as usize;
        let buddy = frame_idx + (1usize << order);
        if buddy < self.span_frames && self.block_is_managed(buddy, 1usize << order) {
            self.set_free(order, buddy, true);
            self.free_counts[order] += 1;
            self.total_free_frames += 1usize << order;
        }
        // If buddy is outside managed memory (hole/unmanaged tail), it is not made free.
        Some(large)
    }

    /// Frees a block previously allocated with [`Self::alloc`].
    pub fn free(&mut self, addr: u64, order: usize) -> Result<(), BuddyError> {
        if order > MAX_ORDER {
            return Err(BuddyError::InvalidOrder);
        }
        let block_bytes = PAGE_SIZE << order;
        if !is_aligned_u64(addr, block_bytes) {
            return Err(BuddyError::Unaligned);
        }
        let rel = addr.checked_sub(self.base).ok_or(BuddyError::OutOfRange)?;
        if !is_aligned_u64(rel, PAGE_SIZE) {
            return Err(BuddyError::Unaligned);
        }
        let frame_idx = (rel / PAGE_SIZE) as usize;
        let block_frames = 1usize << order;
        if frame_idx
            .checked_add(block_frames)
            .ok_or(BuddyError::OutOfRange)?
            > self.span_frames
        {
            return Err(BuddyError::OutOfRange);
        }
        if addr < FIRST_MIB {
            return Err(BuddyError::OutOfRange);
        }
        if !self.block_is_managed(frame_idx, block_frames) {
            return Err(BuddyError::OutOfRange);
        }
        if self.get_free(order, frame_idx) {
            return Err(BuddyError::DoubleFree);
        }
        if !self.get_alloc(order, frame_idx) {
            if self.is_free_ancestor(frame_idx, order) {
                return Err(BuddyError::DoubleFree);
            }
            return Err(BuddyError::NotAllocated);
        }

        self.set_alloc(order, frame_idx, false);
        self.free_block_and_coalesce(frame_idx, order);
        Ok(())
    }

    fn free_block_and_coalesce(&mut self, mut frame_idx: usize, mut order: usize) {
        while order < MAX_ORDER {
            let buddy = frame_idx ^ (1usize << order);
            let block_frames = 1usize << order;
            if buddy + block_frames > self.span_frames {
                break;
            }
            if !self.block_is_managed(buddy, block_frames) {
                break;
            }
            if !self.get_free(order, buddy) {
                break;
            }
            // Merge: remove buddy from current order.
            self.set_free(order, buddy, false);
            self.free_counts[order] -= 1;
            self.total_free_frames -= block_frames;
            frame_idx = core::cmp::min(frame_idx, buddy);
            order += 1;
        }
        self.set_free(order, frame_idx, true);
        self.free_counts[order] += 1;
        self.total_free_frames += 1usize << order;
    }

    fn is_free_ancestor(&self, frame_idx: usize, order: usize) -> bool {
        let mut o = order;
        let mut idx = frame_idx;
        while o <= MAX_ORDER {
            let block_frames = 1usize << o;
            let base = idx & !(block_frames - 1);
            if base + block_frames <= self.span_frames && self.get_free(o, base) {
                return true;
            }
            if o == MAX_ORDER {
                break;
            }
            idx = base;
            o += 1;
        }
        false
    }

    fn block_is_managed(&self, frame_idx: usize, block_frames: usize) -> bool {
        let Some(end) = frame_idx.checked_add(block_frames) else {
            return false;
        };
        if end > self.span_frames {
            return false;
        }
        let mut i = frame_idx;
        while i < end {
            if !self.get_managed(i) {
                return false;
            }
            i += 1;
        }
        true
    }

    fn block_is_unmanaged(&self, frame_idx: usize, block_frames: usize) -> bool {
        let Some(end) = frame_idx.checked_add(block_frames) else {
            return false;
        };
        if end > self.span_frames {
            return false;
        }
        for i in frame_idx..end {
            if self.get_managed(i) {
                return false;
            }
        }
        true
    }

    fn block_count(&self, order: usize) -> usize {
        let frames_per_block = 1usize << order;
        self.span_frames.div_ceil(frames_per_block)
    }

    fn words_per_bitmap(&self) -> usize {
        words_for_bits(self.span_frames)
    }

    fn bitmap_index_for_order(
        &self,
        order: usize,
        is_alloc: bool,
        frame_idx: usize,
    ) -> Option<(usize, u64)> {
        if order > MAX_ORDER || frame_idx >= self.span_frames {
            return None;
        }
        let words_per = self.words_per_bitmap();
        let bit = frame_idx;
        let word = bit / 64;
        let bit_in_word = (bit % 64) as u64;
        if word >= words_per {
            return None;
        }
        let bitmap_ord = order + if is_alloc { ORDER_COUNT } else { 0 };
        let base_word = bitmap_ord.checked_mul(words_per)?;
        let idx = base_word.checked_add(word)?;
        if idx >= self.storage.len() {
            return None;
        }
        Some((idx, 1u64 << bit_in_word))
    }

    fn managed_bitmap_index(&self, frame_idx: usize) -> Option<(usize, u64)> {
        if frame_idx >= self.span_frames {
            return None;
        }
        let words_per = self.words_per_bitmap();
        let word = frame_idx / 64;
        let bit_in_word = (frame_idx % 64) as u64;
        if word >= words_per {
            return None;
        }
        let base_word = ORDER_COUNT.checked_mul(2)?.checked_mul(words_per)?;
        let idx = base_word.checked_add(word)?;
        if idx >= self.storage.len() {
            return None;
        }
        Some((idx, 1u64 << bit_in_word))
    }

    fn get_free(&self, order: usize, frame_idx: usize) -> bool {
        self.get_bit(order, false, frame_idx)
    }

    fn set_free(&mut self, order: usize, frame_idx: usize, value: bool) {
        self.set_bit(order, false, frame_idx, value);
    }

    fn get_alloc(&self, order: usize, frame_idx: usize) -> bool {
        self.get_bit(order, true, frame_idx)
    }

    fn set_alloc(&mut self, order: usize, frame_idx: usize, value: bool) {
        self.set_bit(order, true, frame_idx, value);
    }

    fn get_bit(&self, order: usize, is_alloc: bool, frame_idx: usize) -> bool {
        match self.bitmap_index_for_order(order, is_alloc, frame_idx) {
            Some((idx, mask)) => (self.storage[idx] & mask) != 0,
            None => false,
        }
    }

    fn set_bit(&mut self, order: usize, is_alloc: bool, frame_idx: usize, value: bool) {
        if let Some((idx, mask)) = self.bitmap_index_for_order(order, is_alloc, frame_idx) {
            if value {
                self.storage[idx] |= mask;
            } else {
                self.storage[idx] &= !mask;
            }
        }
    }

    fn get_managed(&self, frame_idx: usize) -> bool {
        match self.managed_bitmap_index(frame_idx) {
            Some((idx, mask)) => (self.storage[idx] & mask) != 0,
            None => false,
        }
    }

    fn set_managed_range(&mut self, frame_idx: usize, count: usize, value: bool) {
        let mut i = 0usize;
        while i < count {
            let Some((idx, mask)) = self.managed_bitmap_index(frame_idx + i) else {
                return;
            };
            if value {
                self.storage[idx] |= mask;
            } else {
                self.storage[idx] &= !mask;
            }
            i += 1;
        }
    }
}

/// Computes how many `u64` words are needed for buddy metadata for a physical
/// span described by `regions`.
///
/// Only usable regions at/above 1 MiB are considered.
pub fn metadata_word_count(regions: &[MemoryRegion]) -> usize {
    let Some((_, span_frames)) = managed_span(regions) else {
        return 0;
    };
    let words_per = words_for_bits(span_frames);
    words_per.saturating_mul(ORDER_COUNT.saturating_mul(2).saturating_add(1))
}

/// Returns `(managed_base, span_frames)` for the given regions.
///
/// The base is aligned down to [`MAX_BLOCK_SIZE`] to make buddy pairing valid
/// across the managed span. Only usable regions at/above 1 MiB are considered.
pub fn managed_span(regions: &[MemoryRegion]) -> Option<(u64, usize)> {
    let mut min_base: Option<u64> = None;
    let mut max_end: u64 = 0;
    for r in regions {
        if !r.kind.is_usable() {
            continue;
        }
        let Some(end) = r.base.checked_add(r.len) else {
            continue;
        };
        let start = core::cmp::max(r.base, FIRST_MIB);
        if end <= start {
            continue;
        }
        min_base = Some(match min_base {
            Some(m) => core::cmp::min(m, start),
            None => start,
        });
        max_end = core::cmp::max(max_end, end);
    }
    let min_base = min_base?;
    let managed_base = align_down_u64(min_base, MAX_BLOCK_SIZE);
    if max_end <= managed_base {
        return None;
    }
    let span_bytes = max_end - managed_base;
    let span_frames = span_bytes.div_ceil(PAGE_SIZE) as usize;
    Some((managed_base, span_frames))
}

const fn words_for_bits(bits: usize) -> usize {
    bits.div_ceil(64)
}

const fn align_down_u64(value: u64, align: u64) -> u64 {
    value & !align.wrapping_sub(1)
}

const fn align_up_u64(value: u64, align: u64) -> u64 {
    let mask = align.wrapping_sub(1);
    match value.checked_add(mask) {
        Some(v) => v & !mask,
        None => value,
    }
}

const fn is_aligned_u64(value: u64, align: u64) -> bool {
    align != 0 && (value & (align - 1)) == 0
}
