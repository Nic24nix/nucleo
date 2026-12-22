//! Minimal BSP per-CPU state for M3.

use core::cell::UnsafeCell;

use super::cpu;
use crate::kinfo;

#[repr(C, align(64))]
pub struct PerCpu {
    /// Logical CPU id (BSP = 0).
    pub cpu_id: u32,
    /// LAPIC id.
    pub apic_id: u32,
    _pad: [u8; 56],
}

struct SyncCell<T>(UnsafeCell<T>);
// SAFETY: M3 is single-CPU (BSP only). No APs are started and this static is
// accessed only on the BSP during early boot / controlled test windows.
unsafe impl<T> Sync for SyncCell<T> {}

static BSP_PERCPU: SyncCell<PerCpu> = SyncCell(UnsafeCell::new(PerCpu {
    cpu_id: 0,
    apic_id: 0,
    _pad: [0; 56],
}));

/// Initializes BSP PerCpu and installs GS_BASE pointing to it.
pub fn init_bsp(apic_id: u32) -> u64 {
    let ptr = BSP_PERCPU.0.get();
    // SAFETY: Single BSP early boot; no concurrent access. `ptr` points to a
    // static, 64-byte-aligned PerCpu in kernel memory.
    unsafe {
        (*ptr).cpu_id = 0;
        (*ptr).apic_id = apic_id;
    }
    let addr = ptr as u64;
    cpu::write_gs_base(addr);
    let read_back = cpu::read_gs_base();
    if read_back != addr {
        panic!(
            "M3: GS_BASE readback mismatch: wrote {:#018x} read {:#018x}",
            addr, read_back
        );
    }
    kinfo!(
        "M3: percpu bsp gs_base={:#018x} cpu_id=0 apic_id={}",
        read_back,
        apic_id
    );
    addr
}
