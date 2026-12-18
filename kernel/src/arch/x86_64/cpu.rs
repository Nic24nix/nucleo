//! Basic `x86_64` CPU control helpers.

use core::arch::asm;

/// Disables maskable hardware interrupts (`cli`).
#[inline]
pub fn disable_irqs() {
    // SAFETY: Clearing IF only masks interrupts on the current CPU core.
    unsafe {
        asm!("cli", options(nomem, nostack));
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
