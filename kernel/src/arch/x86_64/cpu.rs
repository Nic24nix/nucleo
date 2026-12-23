//! Basic `x86_64` CPU control helpers.

use core::arch::asm;

const IA32_EFER: u32 = 0xc000_0080;
const IA32_PAT: u32 = 0x0000_0277;
const IA32_GS_BASE: u32 = 0xC000_0101;
const EFER_NXE: u64 = 1 << 11;
const CR0_WP: u64 = 1 << 16;

/// Disables maskable hardware interrupts (`cli`).
#[inline]
pub fn disable_irqs() {
    // SAFETY: Clearing IF only masks interrupts on the current CPU core.
    unsafe {
        asm!("cli", options(nomem, nostack));
    }
}

/// Enables maskable hardware interrupts (`sti`).
#[inline]
pub fn enable_irqs() {
    // SAFETY: Caller ensures IDT/handlers and interrupt-controller state are
    // initialized before enabling IRQ delivery on the current CPU.
    unsafe {
        asm!("sti", options(nomem, nostack));
    }
}

/// Runs an infinite `sti; hlt` loop (for M3 after the smoke test passes).
pub fn sti_hlt_loop() -> ! {
    loop {
        // SAFETY: Called after IDT and periodic tick handler are installed;
        // `sti` enables IRQs on the BSP and `hlt` wakes on the next interrupt.
        // `nomem` is omitted because the tick handler writes TICK_COUNT/TICK_TSCS.
        unsafe {
            asm!("sti", "hlt", options(nostack));
        }
    }
}

/// Halts the CPU indefinitely with interrupts disabled.
pub fn halt_loop() -> ! {
    disable_irqs();
    loop {
        // SAFETY: `hlt` suspends execution until the next interrupt/NMI;
        // safe in ring 0.
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
    }
}

/// Triggers a software breakpoint exception (`#BP`, vector 3) for self-tests.
#[inline]
pub fn trigger_breakpoint() {
    // SAFETY: Our IDT installs a recoverable `#BP` handler that logs and returns.
    unsafe {
        asm!("int3", options(nomem, nostack));
    }
}

/// Reads the faulting linear address from control register `CR2`.
#[inline]
pub fn read_cr2() -> u64 {
    let value: u64;
    // SAFETY: Reading CR2 in ring 0 has no side effects.
    unsafe {
        asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

fn read_cr0() -> u64 {
    let value: u64;
    // SAFETY: Reading CR0 in ring 0 has no side effects.
    unsafe {
        asm!("mov {}, cr0", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Reads an MSR.
pub fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: RDMSR is privileged; kernel runs in ring 0. Caller passes an
    // architectural MSR address.
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

/// Writes an MSR.
pub fn wrmsr(msr: u32, value: u64) {
    let lo = value as u32;
    let hi = (value >> 32) as u32;
    // SAFETY: WRMSR is privileged; kernel runs in ring 0. Caller controls the
    // MSR and value being written.
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") lo,
            in("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
}

fn read_msr(msr: u32) -> u64 {
    rdmsr(msr)
}

/// Reports whether the CPU advertises the NX bit in extended CPUID leaf 1.
pub fn supports_nx() -> bool {
    let max_ext = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    if max_ext < 0x8000_0001 {
        return false;
    }
    core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 20) != 0
}

/// Reads `IA32_PAT` without modifying it.
pub fn read_pat() -> u64 {
    read_msr(IA32_PAT)
}

/// Writes `IA32_GS_BASE`.
pub fn write_gs_base(value: u64) {
    wrmsr(IA32_GS_BASE, value);
}

/// Reads `IA32_GS_BASE`.
pub fn read_gs_base() -> u64 {
    rdmsr(IA32_GS_BASE)
}

/// Reads the Time Stamp Counter (`RDTSC`).
#[inline]
pub fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: RDTSC is a privileged-free architectural instruction; serializing
    // is not required for approximate frequency calibration / monotonic time.
    unsafe {
        asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    }
    ((hi as u64) << 32) | (lo as u64)
}

/// Enables `EFER.NXE` when needed.
///
/// Returns `true` when the bit was changed, `false` when it was already set.
/// The caller must ensure the CPU supports NX before calling this.
pub fn enable_efer_nxe() -> bool {
    let efer = read_msr(IA32_EFER);
    if efer & EFER_NXE != 0 {
        return false;
    }
    let value = efer | EFER_NXE;
    let lo = value as u32;
    let hi = (value >> 32) as u32;
    // SAFETY: `wrmsr` is privileged, but this kernel executes in ring 0. Only
    // `EFER.NXE` is changed; all other EFER bits are written back unchanged.
    // NX support is checked by the caller before enabling the bit.
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") IA32_EFER,
            in("eax") lo,
            in("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
    true
}

/// Enables `CR0.WP` when needed.
///
/// Returns `true` when the bit was changed, `false` when it was already set.
pub fn enable_cr0_wp() -> bool {
    let cr0 = read_cr0();
    if cr0 & CR0_WP != 0 {
        return false;
    }
    // SAFETY: `mov cr0` is privileged, but this kernel executes in ring 0. Only
    // WP is set; every other CR0 bit is written back unchanged, so paging and
    // protected mode remain enabled.
    unsafe {
        asm!("mov cr0, {}", in(reg) cr0 | CR0_WP, options(nomem, nostack, preserves_flags));
    }
    true
}

/// Loads a physical `PML4` address into `CR3`, flushing non-global TLB entries.
pub fn write_cr3(phys: u64) {
    debug_assert!(phys.is_multiple_of(nucleo_mm::memmap::PAGE_SIZE));
    // SAFETY: `mov cr3` is privileged, but this kernel executes in ring 0.
    // The caller passes the physical address of a fully built, 4 KiB-aligned
    // PML4 whose tables are already populated through the current address space.
    unsafe {
        asm!("mov cr3, {}", in(reg) phys, options(nomem, nostack, preserves_flags));
    }
}
