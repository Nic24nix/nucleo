//! Legacy 8259 PIC masking (M3).
//!
//! The kernel uses LAPIC/IOAPIC for interrupt delivery; the PIC is masked and
//! left disabled.

use super::port::{inb, outb};

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;

/// Masks both PICs and returns true when both mask registers read back as 0xFF.
pub fn mask_and_disable() -> bool {
    // SAFETY: Ports 0x20/0x21/0xA0/0xA1 are the legacy 8259 PIC command/data
    // ports on x86 PCs. Writing 0xFF masks all IRQ lines; reading data ports
    // observes the mask registers. This runs on the BSP with IF=0.
    unsafe {
        outb(PIC1_DATA, 0xFF);
        outb(PIC2_DATA, 0xFF);
        let m1 = inb(PIC1_DATA);
        let m2 = inb(PIC2_DATA);
        // Acknowledge any pending IRQ (harmless when masked).
        outb(PIC1_CMD, 0x20);
        outb(PIC2_CMD, 0x20);
        m1 == 0xFF && m2 == 0xFF
    }
}
