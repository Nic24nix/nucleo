//! Local APIC (xAPIC MMIO mode) minimal BSP init for M3.

use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};

use super::paging;
use crate::kinfo;

static LAPIC_BASE_VIRT: AtomicU64 = AtomicU64::new(0);

const IA32_APIC_BASE: u32 = 0x1B;
const APIC_BASE_X2APIC_ENABLE: u64 = 1 << 10;
const APIC_BASE_GLOBAL_ENABLE: u64 = 1 << 11;
const APIC_BASE_ADDR_MASK: u64 = 0xffff_f000;

const REG_ID: u32 = 0x020;
const REG_VERSION: u32 = 0x030;
const REG_EOI: u32 = 0x0B0;
const REG_SVR: u32 = 0x0F0;
const REG_ISR_BASE: u32 = 0x100;
const REG_TIMER_LVT: u32 = 0x320;
const REG_TIMER_INITIAL: u32 = 0x380;
const REG_TIMER_CURRENT: u32 = 0x390;
const REG_TIMER_DIV: u32 = 0x3E0;
const REG_ICR_LOW: u32 = 0x300;
const REG_ICR_HIGH: u32 = 0x310;

const TIMER_DIV_FIXED: u32 = 0b0011; // divide by 16
const TIMER_LVT_PERIODIC: u32 = 0b01 << 17;
const TIMER_LVT_MASKED: u32 = 1 << 16;

const SVR_ENABLE: u32 = 1 << 8;
const SPURIOUS_VECTOR: u32 = 0xFF;

const ICR_DELIVERY_FIXED: u32 = 0b000 << 8;
const ICR_LEVEL_ASSERT: u32 = 1 << 14;
const ICR_TRIGGER_EDGE: u32 = 0 << 15;
const ICR_DEST_SELF: u32 = 0b01 << 18;
const ICR_PENDING: u32 = 1 << 12;

pub struct Lapic {
    base: *mut u32,
    pub id: u32,
    pub version: u32,
}

fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: RDMSR is privileged; kernel runs in ring 0. The MSR is architectural.
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((hi as u64) << 32) | lo as u64
}

fn wrmsr(msr: u32, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as u32;
    // SAFETY: WRMSR is privileged; kernel runs in ring 0. Caller controls MSR/value.
    unsafe {
        core::arch::asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") lo,
            in("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
}

impl Lapic {
    pub fn init(expected_phys: u64) -> Self {
        let apic_base = rdmsr(IA32_APIC_BASE);
        if apic_base & APIC_BASE_X2APIC_ENABLE != 0 {
            panic!(
                "M3: x2APIC active (IA32_APIC_BASE={:#018x}); xAPIC MMIO path unsupported",
                apic_base
            );
        }
        let phys = apic_base & APIC_BASE_ADDR_MASK;
        if phys != (expected_phys & APIC_BASE_ADDR_MASK) {
            panic!(
                "M3: LAPIC base mismatch: IA32_APIC_BASE phys={:#018x} MADT={:#018x}",
                phys, expected_phys
            );
        }
        let enabled = apic_base & APIC_BASE_GLOBAL_ENABLE != 0;
        if !enabled {
            wrmsr(IA32_APIC_BASE, apic_base | APIC_BASE_GLOBAL_ENABLE);
        }
        let base = paging::map_mmio(phys, 0x1000) as *mut u32;
        LAPIC_BASE_VIRT.store(base as u64, Ordering::Release);
        let mut lapic = Self {
            base,
            id: 0,
            version: 0,
        };
        // Set spurious vector and software-enable the LAPIC.
        lapic.write(REG_SVR, SVR_ENABLE | SPURIOUS_VECTOR);
        lapic.id = lapic.read(REG_ID) >> 24;
        lapic.version = lapic.read(REG_VERSION);
        kinfo!(
            "M3: lapic phys={:#018x} id={} version={:#010x} svr={:#010x}",
            phys,
            lapic.id,
            lapic.version,
            lapic.read(REG_SVR)
        );
        lapic
    }

    pub fn read(&self, reg: u32) -> u32 {
        // SAFETY: `base` points to LAPIC MMIO mapped UC by paging::map_mmio.
        // Register offset is within LAPIC page; access is aligned u32 MMIO read.
        unsafe { ptr::read_volatile(self.base.byte_add(reg as usize)) }
    }

    pub fn write(&mut self, reg: u32, value: u32) {
        // SAFETY: Same as read; aligned u32 MMIO write to LAPIC register.
        unsafe { ptr::write_volatile(self.base.byte_add(reg as usize), value) }
    }

    pub fn isr_bit_set(&self, vector: u8) -> bool {
        let reg = REG_ISR_BASE + ((vector as u32 / 32) * 0x10);
        let bit = (vector % 32) as u32;
        (self.read(reg) & (1u32 << bit)) != 0
    }

    pub fn send_self_ipi(&mut self, vector: u8) {
        // ICR_HIGH must be written before ICR_LOW.
        self.write(REG_ICR_HIGH, 0);
        self.write(
            REG_ICR_LOW,
            (vector as u32)
                | ICR_DELIVERY_FIXED
                | ICR_LEVEL_ASSERT
                | ICR_TRIGGER_EDGE
                | ICR_DEST_SELF,
        );
        for _ in 0..1_000_000 {
            if self.read(REG_ICR_LOW) & ICR_PENDING == 0 {
                return;
            }
            core::hint::spin_loop();
        }
        panic!("M3: LAPIC self-IPI delivery pending timeout");
    }

    /// Calibrates the LAPIC timer against `monotonic_ns` (HPET or PIT-calibrated
    /// TSC) over a ~`period_ns` window with a fixed divisor, then starts periodic
    /// delivery on `vector`. Must be called on BSP with IF=0.
    pub fn start_periodic_tick(&mut self, vector: u8, period_ns: u64) -> u32 {
        self.write(REG_TIMER_DIV, TIMER_DIV_FIXED);
        // Start masked so no interrupt fires during calibration.
        self.write(
            REG_TIMER_LVT,
            TIMER_LVT_PERIODIC | TIMER_LVT_MASKED | (vector as u32),
        );
        self.write(REG_TIMER_INITIAL, u32::MAX);

        let start = crate::arch::time::monotonic_ns();
        let deadline = start.saturating_add(period_ns);
        for _ in 0..500_000_000 {
            if crate::arch::time::monotonic_ns() >= deadline {
                break;
            }
            core::hint::spin_loop();
        }
        let elapsed = crate::arch::time::monotonic_ns().saturating_sub(start);
        if elapsed < period_ns / 2 {
            panic!(
                "M3: LAPIC timer calibration clock stalled (elapsed={})",
                elapsed
            );
        }
        let current = self.read(REG_TIMER_CURRENT);
        let ticks = u32::MAX.wrapping_sub(current);
        if ticks == 0 {
            panic!("M3: LAPIC timer calibration produced zero ticks");
        }

        // Reload with the calibrated period and unmask the timer interrupt.
        self.write(REG_TIMER_INITIAL, ticks);
        self.write(REG_TIMER_LVT, TIMER_LVT_PERIODIC | (vector as u32));
        crate::kinfo!(
            "M3: lapic timer ticks_per_10ms={} divisor=16 vector={:#04x}",
            ticks,
            vector
        );
        ticks
    }
}

/// Sends EOI to the current LAPIC using the stored MMIO base.
///
/// # Safety
/// Must be called only from interrupt context for a LAPIC-delivered interrupt
/// vector that requires EOI (never for spurious vector 0xFF), after LAPIC init.
pub unsafe fn eoi_current() {
    let base = LAPIC_BASE_VIRT.load(Ordering::Relaxed) as *mut u32;
    if base.is_null() {
        return;
    }
    // SAFETY: Caller guarantees this is an interrupt context needing LAPIC EOI.
    // `base` was set during LAPIC init to a valid mapped LAPIC MMIO address.
    unsafe {
        ptr::write_volatile(base.byte_add(REG_EOI as usize), 0);
    }
}
