//! Low-level x86_64 I/O port helpers.

use core::arch::asm;

/// Writes a single byte to an I/O port.
///
/// # Safety
/// The caller must ensure `port` is a valid hardware I/O port and that writing
/// `value` cannot violate memory safety or corrupt unrelated device state.
#[inline]
pub unsafe fn outb(port: u16, value: u8) {
    // SAFETY: Caller guarantees the port and value are valid for this hardware operation.
    unsafe {
        asm!(
            "out dx, al",
            in("dx") port,
            in("al") value,
            options(nomem, nostack, preserves_flags)
        );
    }
}

/// Reads a single byte from an I/O port.
///
/// # Safety
/// The caller must ensure `port` is a valid hardware I/O port whose read has no
/// unexpected side effects that violate kernel invariants.
#[inline]
pub unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: Caller guarantees the port is valid to read.
    unsafe {
        asm!(
            "in al, dx",
            out("al") value,
            in("dx") port,
            options(nomem, nostack, preserves_flags)
        );
    }
    value
}
