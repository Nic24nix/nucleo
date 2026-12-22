//! `x86_64` architecture implementation (M1 subset).

pub mod acpi;
pub mod boot;
pub mod cpu;
pub mod gdt;
pub mod idt;
pub mod paging;
pub mod port;
pub mod serial;
pub mod tss;

/// Human-readable architecture identifier.
pub const ARCH_NAME: &str = "x86_64";

/// Initializes early CPU descriptor tables (`TSS`, `GDT`, and `IDT`).
pub fn init_early() {
    tss::init();
    gdt::init(tss::tss_addr());
    idt::init();
}
