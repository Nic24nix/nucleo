//! HPET MMIO access (M3). No interrupts.

use core::ptr;

use core::sync::atomic::{AtomicU64, Ordering};

use super::paging;
use crate::{kinfo, kwarn};

static HPET_COUNTER_VIRT: AtomicU64 = AtomicU64::new(0);

const REG_CAP: u64 = 0x000;
const REG_CFG: u64 = 0x010;
const REG_COUNTER: u64 = 0x0F0;

const CAP_COUNTER_SIZE_CAP: u64 = 1 << 13;
const CFG_ENABLE: u64 = 1 << 0;

/// MMIO-backed HPET main counter.
pub struct Hpet {
    base: *mut u8,
    pub period_fs: u64,
    pub width_64: bool,
}

impl Hpet {
    /// Maps HPET MMIO (call with IF=0), validates capabilities, enables it,
    /// and confirms the counter advances.
    pub fn try_init(phys: u64) -> Option<Self> {
        let base = paging::map_mmio(phys, 0x1000);
        // SAFETY: `base` points to HPET MMIO mapped UC by paging::map_mmio.
        // REG_CAP is an aligned 64-bit MMIO read inside the HPET page.
        let cap = unsafe { ptr::read_volatile(base.add(REG_CAP as usize) as *const u64) };
        let period_fs = cap >> 32;
        let width_64 = (cap & CAP_COUNTER_SIZE_CAP) != 0;
        if period_fs == 0 || period_fs > 100_000_000 {
            kwarn!(
                "M3: HPET invalid period_fs={} (phys={:#018x})",
                period_fs,
                phys
            );
            return None;
        }
        let hpet = Self {
            base,
            period_fs,
            width_64,
        };
        // SAFETY: `base` is a mapped UC HPET MMIO page; REG_COUNTER is inside it.
        let counter_ptr = unsafe { base.add(REG_COUNTER as usize) };
        HPET_COUNTER_VIRT.store(counter_ptr as u64, Ordering::Release);
        // SAFETY: Same MMIO mapping; REG_CFG/REG_COUNTER are within HPET page.
        unsafe {
            let cfg_ptr = hpet.base.add(REG_CFG as usize) as *mut u64;
            let cfg = ptr::read_volatile(cfg_ptr as *const u64) | CFG_ENABLE;
            ptr::write_volatile(cfg_ptr, cfg);
        }
        let c1 = hpet.counter();
        for _ in 0..1_000_000 {
            core::hint::spin_loop();
        }
        let c2 = hpet.counter();
        let advances = c2 != c1;
        kinfo!(
            "M3: hpet period_fs={} width={} counter_advances={}",
            period_fs,
            if width_64 { 64 } else { 32 },
            if advances { "yes" } else { "no" }
        );
        if !advances {
            kwarn!("M3: HPET counter did not advance");
            return None;
        }
        Some(hpet)
    }

    /// Reads the HPET main counter register.
    pub fn counter(&self) -> u64 {
        // SAFETY: HPET MMIO mapped UC; aligned 64-bit read of main counter.
        unsafe { ptr::read_volatile(self.base.add(REG_COUNTER as usize) as *const u64) }
    }
}

/// Reads the already-mapped HPET counter register (for time::monotonic_ns).
///
/// # Safety
/// Must only be called after Hpet::try_init succeeded on the BSP.
pub unsafe fn counter_virt_read() -> u64 {
    let ptr = HPET_COUNTER_VIRT.load(Ordering::Relaxed) as *const u64;
    // SAFETY: Caller guarantees HPET init succeeded; pointer is a valid UC
    // aligned mapping of the HPET main counter register.
    unsafe { core::ptr::read_volatile(ptr) }
}
