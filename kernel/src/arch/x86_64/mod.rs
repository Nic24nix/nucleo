//! `x86_64` architecture implementation (M1/M2/M3 subset).

pub mod acpi;
pub mod boot;
pub mod cpu;
pub mod gdt;
pub mod hpet;
pub mod idt;
pub mod ioapic;
pub mod lapic;
pub mod paging;
pub mod percpu;
pub mod pic;
pub mod port;
pub mod serial;
pub mod time;
pub mod tss;

/// Human-readable architecture identifier.
pub const ARCH_NAME: &str = "x86_64";

/// Initializes early CPU descriptor tables (`TSS`, `GDT`, and `IDT`).
pub fn init_early() {
    tss::init();
    gdt::init(tss::tss_addr());
    idt::init();
}
