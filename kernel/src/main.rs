//! `nucleo` — Monolithic, modular OS kernel in Rust (`no_std`).
//!
//! M1: Boot (Limine Base Rev. 3), early serial console, logger, GDT, TSS, IDT,
//! and exception handlers.

#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

mod arch;
#[path = "lib/mod.rs"]
mod klib;

use core::panic::PanicInfo;

use crate::arch::MemRegionKind;
use crate::klib::log::{self, LogLevel};

/// Main architecture-independent kernel entry point.
///
/// Called by the architecture boot stub after switching to a dedicated
/// 16-byte-aligned bootstrap stack and parsing bootloader information.
pub fn kernel_main(boot: &arch::BootInfo) -> ! {
    arch::serial::init();
    log::init(LogLevel::Debug);

    kinfo!("Hello kernel! (nucleo v0.1.0, arch={})", arch::ARCH_NAME);
    kinfo!(
        "Limine base revision accepted; HHDM offset = {:#018x}",
        boot.hhdm_offset
    );

    if let (Some(phys), Some(virt)) = (boot.kernel_phys_base, boot.kernel_virt_base) {
        kinfo!("Kernel loaded: phys={:#018x}, virt={:#018x}", phys, virt);
    }

    if let Some(cmdline) = boot.cmdline {
        kinfo!("Command line: \"{}\"", cmdline);
    } else {
        kinfo!("Command line: <none>");
    }

    if let Some(rsdp_phys) = boot.rsdp_phys {
        kinfo!(
            "ACPI RSDP physical address: {:#018x} (not mapped in Rev 3 HHDM)",
            rsdp_phys
        );
    } else {
        kwarn!("ACPI RSDP not provided by bootloader");
    }

    if let Some(fb) = boot.framebuffer {
        kinfo!(
            "Framebuffer: {}x{}x{} pitch={} addr={:#018x}",
            fb.width,
            fb.height,
            fb.bpp,
            fb.pitch,
            fb.addr
        );
    } else {
        kinfo!("Framebuffer: <none>");
    }

    if let Some(module) = boot.initramfs {
        kinfo!(
            "Initramfs module: addr={:#018x} size={} bytes cmdline=\"{}\"",
            module.addr,
            module.size,
            module.cmdline
        );
    } else {
        kinfo!("Initramfs module: <none>");
    }

    kinfo!("Memory map ({} entries):", boot.memmap_len);
    let mut usable_bytes: u64 = 0;
    for region in boot.memmap() {
        let kind_str = match region.kind {
            MemRegionKind::Usable => {
                usable_bytes = usable_bytes.saturating_add(region.length);
                "Usable"
            }
            MemRegionKind::Reserved => "Reserved",
            MemRegionKind::AcpiReclaimable => "ACPI Reclaimable",
            MemRegionKind::AcpiNvs => "ACPI NVS",
            MemRegionKind::BadMemory => "Bad Memory",
            MemRegionKind::BootloaderReclaimable => "Bootloader Reclaimable",
            MemRegionKind::ExecutableAndModules => "Executable & Modules",
            MemRegionKind::Framebuffer => "Framebuffer",
            MemRegionKind::Unknown => "Unknown",
        };
        kdebug!(
            "  [{:#018x} .. {:#018x})  {:>10} KiB  {}",
            region.base,
            region.base.saturating_add(region.length),
            region.length / 1024,
            kind_str
        );
    }
    kinfo!(
        "Total usable RAM: {} MiB ({} bytes)",
        usable_bytes / (1024 * 1024),
        usable_bytes
    );

    kinfo!("Initializing CPU descriptor tables (GDT, TSS, IDT)...");
    arch::init_early();
    kinfo!("GDT, TSS (IST1-3), and IDT initialized.");

    // M1 self-test: verify that a recoverable exception (#BP / int3) is caught
    // by the IDT and returns cleanly without triple-faulting.
    kinfo!("Running M1 self-test: triggering #BP (int3)...");
    arch::cpu::trigger_breakpoint();
    kinfo!("M1 self-test passed: returned cleanly from #BP handler.");

    // M2: normalize the bootloader memory map and carve out metadata for the
    //     buddy PMM.  This must run before the buddy allocator is initialised
    //     in the next commit, but we do it now so that the kernel has a
    //     deterministic, page-aligned view of usable RAM.
    // Use a fixed-size array because we are in a `no_std` context without `alloc`.
    const MAX_MAP: usize = nucleo_mm::memmap::MAX_REGIONS;
    let mmap: [nucleo_mm::memmap::MemoryRegion; MAX_MAP] = {
        let mut arr = [nucleo_mm::memmap::MemoryRegion::new(0, 0, nucleo_mm::memmap::MemoryKind::Reserved); MAX_MAP];
        let mut idx = 0;
        for r in boot.memmap().iter().take(MAX_MAP) {
            arr[idx] = nucleo_mm::memmap::MemoryRegion::new(r.base, r.length, nucleo_mm::memmap::MemoryKind::from_limine(r.kind as u64));
            idx += 1;
        }
        arr
    };
    let mut out = nucleo_mm::memmap::RegionBuf::new();
    nucleo_mm::memmap::normalize(&mmap, &mut out).expect("normalize boot memmap");
    let normalized_len = out.entries.len();
    // Store the normalized map and the first usable region for buddy metadata.
    // The buddy allocator (next commit) will use `out.as_slice()` and the first
    // region as the metadata carve-out location.
    kdebug!(
        "PMM: normalized {} regions (first usable at {:#x}",
        normalized_len,
        out.as_slice().first().map_or(0, |r| r.base)
    );

    kinfo!(
        "M1 complete. Ring buffer contains {} bytes. Halting.",
        log::buffered_len()
    );
    arch::cpu::halt_loop()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    arch::cpu::disable_irqs();
    log::panic_log(info);
    arch::cpu::halt_loop()
}
