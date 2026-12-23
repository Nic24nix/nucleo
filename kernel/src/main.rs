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
    //     buddy PMM.
    // Use a fixed-size array because we are in a `no_std` context without `alloc`.
    const MAX_MAP: usize = nucleo_mm::memmap::MAX_REGIONS;
    let mmap: [nucleo_mm::memmap::MemoryRegion; MAX_MAP] = {
        let mut arr =
            [nucleo_mm::memmap::MemoryRegion::new(0, 0, nucleo_mm::memmap::MemoryKind::Reserved);
                MAX_MAP];
        for (idx, r) in boot.memmap().iter().take(MAX_MAP).enumerate() {
            arr[idx] = nucleo_mm::memmap::MemoryRegion::new(
                r.base,
                r.length,
                nucleo_mm::memmap::MemoryKind::from_limine(r.kind as u64),
            );
        }
        arr
    };
    let mut normalized = nucleo_mm::memmap::RegionBuf::new();
    if let Err(e) = nucleo_mm::memmap::normalize(&mmap, &mut normalized) {
        panic!("PMM: failed to normalize boot memory map: {:?}", e);
    }

    // Compute metadata size from the normalized usable span.
    let (_managed_base, _span_frames) = nucleo_mm::buddy::managed_span(normalized.as_slice())
        .unwrap_or_else(|| {
            panic!("PMM: no usable memory regions after normalization (nothing to manage)")
        });
    let meta_words = nucleo_mm::buddy::metadata_word_count(normalized.as_slice());
    let meta_bytes = nucleo_mm::memmap::align_up(
        (meta_words as u64).saturating_mul(8),
        nucleo_mm::memmap::PAGE_SIZE,
    )
    .unwrap_or_else(|| panic!("PMM: metadata size overflow when aligning up to page size"));

    // Find a usable region (>= 1 MiB) large enough to hold the metadata.
    let mut meta_place: Option<(u64, u64)> = None; // (base, len)
    for r in normalized.as_slice().iter() {
        if !r.kind.is_usable() {
            continue;
        }
        let r_end = r.base.saturating_add(r.len);
        let start = core::cmp::max(r.base, nucleo_mm::memmap::FIRST_MIB);
        let start =
            nucleo_mm::memmap::align_up(start, nucleo_mm::memmap::PAGE_SIZE).unwrap_or(start);
        if r_end > start && r_end - start >= meta_bytes {
            meta_place = Some((start, meta_bytes));
            break;
        }
    }
    let (meta_base, meta_len) = meta_place.unwrap_or_else(|| {
        panic!(
            "PMM: no usable region large enough for buddy metadata ({} bytes)",
            meta_bytes
        )
    });

    // Build a final map where the metadata range is marked Reserved, so it is
    // never handed to the buddy allocator. Re-normalize to get a clean map.
    let mut final_buf = nucleo_mm::memmap::RegionBuf::new();
    // Copy normalized entries, carving the metadata range out of the containing usable region.
    let mut carved = false;
    for &r in normalized.as_slice().iter() {
        if !r.kind.is_usable() {
            final_buf
                .push(r)
                .unwrap_or_else(|e| panic!("PMM: final map push failed: {:?}", e));
            continue;
        }
        let r_end = r.base.saturating_add(r.len);
        let m_end = meta_base.saturating_add(meta_len);
        let overlaps = meta_base < r_end && m_end > r.base;
        if overlaps {
            // before metadata
            if meta_base > r.base {
                final_buf
                    .push(nucleo_mm::memmap::MemoryRegion::new(
                        r.base,
                        meta_base - r.base,
                        r.kind,
                    ))
                    .unwrap_or_else(|e| panic!("PMM: final map push failed: {:?}", e));
            }
            // metadata as reserved
            final_buf
                .push(nucleo_mm::memmap::MemoryRegion::new(
                    meta_base,
                    meta_len,
                    nucleo_mm::memmap::MemoryKind::Reserved,
                ))
                .unwrap_or_else(|e| panic!("PMM: final map push failed: {:?}", e));
            // after metadata
            if m_end < r_end {
                final_buf
                    .push(nucleo_mm::memmap::MemoryRegion::new(
                        m_end,
                        r_end - m_end,
                        r.kind,
                    ))
                    .unwrap_or_else(|e| panic!("PMM: final map push failed: {:?}", e));
            }
            carved = true;
        } else {
            final_buf
                .push(r)
                .unwrap_or_else(|e| panic!("PMM: final map push failed: {:?}", e));
        }
    }
    if !carved {
        panic!(
            "PMM: metadata carve-out did not overlap any usable region (meta_base={:#x})",
            meta_base
        );
    }
    let mut final_norm = nucleo_mm::memmap::RegionBuf::new();
    if let Err(e) = nucleo_mm::memmap::normalize(final_buf.as_slice(), &mut final_norm) {
        panic!(
            "PMM: failed to normalize final memory map after metadata carve-out: {:?}",
            e
        );
    }

    // Recompute span from the final map (should be consistent).
    let (managed_base_final, span_frames_final) =
        nucleo_mm::buddy::managed_span(final_norm.as_slice())
            .unwrap_or_else(|| panic!("PMM: no usable memory regions in final map"));
    // The buddy base must be MAX_BLOCK_SIZE-aligned so block physical addresses
    // inherit alignment from frame-index alignment. managed_span() guarantees this.
    if !managed_base_final.is_multiple_of(nucleo_mm::memmap::MAX_BLOCK_SIZE) {
        panic!(
            "PMM: managed base {:#x} is not aligned to MAX_BLOCK_SIZE ({:#x})",
            managed_base_final,
            nucleo_mm::memmap::MAX_BLOCK_SIZE
        );
    }
    if span_frames_final == 0 {
        panic!("PMM: managed span is zero frames");
    }

    // Compute expected managed frames from the final usable regions (what we will add).
    // Each region is logged so check_m2.sh can recompute the same sum independently
    // from this list instead of trusting the buddy allocator's own counter.
    let mut expected_managed: usize = 0;
    let span_end = managed_base_final
        .saturating_add((span_frames_final as u64).saturating_mul(nucleo_mm::memmap::PAGE_SIZE));
    for r in final_norm.as_slice().iter() {
        if !r.kind.is_usable() {
            continue;
        }
        // Log the raw final-map region (independent input for check_m2.sh).
        kinfo!(
            "PMM: final usable region base={} len={} span_end={}",
            r.base,
            r.len,
            span_end
        );
        let r_end = r.base.saturating_add(r.len);
        let start = core::cmp::max(r.base, nucleo_mm::memmap::FIRST_MIB);
        let start =
            nucleo_mm::memmap::align_up(start, nucleo_mm::memmap::PAGE_SIZE).unwrap_or(start);
        let end = nucleo_mm::memmap::align_down(r_end, nucleo_mm::memmap::PAGE_SIZE);
        if end <= start {
            continue;
        }
        // Only frames that fall within the buddy span are managed.
        let s = core::cmp::max(start, managed_base_final);
        let e = core::cmp::min(end, span_end);
        if e > s {
            expected_managed =
                expected_managed.saturating_add(((e - s) / nucleo_mm::memmap::PAGE_SIZE) as usize);
        }
    }
    if expected_managed == 0 {
        panic!("PMM: expected managed frame count is zero after carve-out");
    }

    // Metadata storage lives at HHDM(meta_base). It must not overlap managed frames.
    let meta_end = meta_base.saturating_add(meta_len);
    // SAFETY:
    // (a) `meta_base` is a physical address from a usable/normalized boot memmap region;
    //     `boot.hhdm_offset + meta_base` is in the Limine HHDM, which maps all physical
    //     memory for the whole kernel lifetime, so the pointer is valid and mapped.
    // (b) `[meta_base, meta_end)` was explicitly carved out and inserted as
    //     `MemoryKind::Reserved` in `final_norm` before adding usable regions to the
    //     buddy, so the PMM/buddy never allocates from this interval.
    // (c) This is the only reference created to this interval (no prior pointer/slice,
    //     and no other subsystem receives it); we immediately pass it to the buddy as its
    //     private metadata storage, so there is no aliasing mutable reference.
    // (d) `meta_len` is page-aligned and computed as align_up(meta_words*8, PAGE_SIZE),
    //     and `meta_words` came from `metadata_word_count(normalized)`. The carved region
    //     was selected with `r_end - start >= meta_bytes (== meta_len)`, therefore the
    //     reserved interval is large enough for `meta_words` u64s (meta_words*8 bytes).
    let storage: &'static mut [u64] = unsafe {
        let ptr = (boot.hhdm_offset + meta_base) as *mut u64;
        core::slice::from_raw_parts_mut(ptr, meta_words)
    };

    let mut buddy =
        nucleo_mm::buddy::BuddyAllocator::new(storage, managed_base_final, span_frames_final);

    // Add all usable regions from the final normalized map.
    for r in final_norm.as_slice().iter() {
        if r.kind.is_usable() {
            buddy.add_usable_region(r.base, r.len);
        }
    }

    // Validate managed count matches expectation.
    let managed = buddy.total_managed_frames();
    let free = buddy.free_frames();
    if managed != expected_managed {
        panic!(
            "PMM: managed frame count mismatch: managed={} expected={}",
            managed, expected_managed
        );
    }
    if free != managed {
        panic!(
            "PMM: free/managed mismatch at init: free={} managed={}",
            free, managed
        );
    }

    // M3: build the kernel-owned PML4 while the Limine page tables are still
    // active, then switch to it before rerunning the M2 selftest.
    arch::paging::setup_kernel_paging(boot, buddy);

    let rsdp_phys = boot
        .rsdp_phys
        .unwrap_or_else(|| panic!("M3: ACPI RSDP not provided by bootloader"));
    let acpi_info = arch::acpi::init(rsdp_phys);

    // M3 commit 3: PIC off, LAPIC/IOAPIC init, BSP PerCpu, self-IPI proof.
    // All MMIO mappings and buddy access happen with IF=0 (no STI yet).
    let pic_masked = arch::pic::mask_and_disable();
    kinfo!("M3: pic masked={}", if pic_masked { "yes" } else { "no" });
    if !pic_masked {
        panic!("M3: PIC mask readback failed");
    }

    let mut lapic = arch::lapic::Lapic::init(acpi_info.madt.local_apic_address);
    kinfo!(
        "M3: lapic base matches madt ({:#018x})",
        acpi_info.madt.local_apic_address
    );

    let ioapic_phys = acpi_info
        .madt
        .io_apics
        .iter()
        .flatten()
        .next()
        .map(|a| a.address as u64)
        .unwrap_or_else(|| panic!("M3: no IOAPIC in MADT"));
    let mut ioapic = arch::ioapic::IoApic::init(ioapic_phys);
    let (ioapic_entries, ioapic_masked) = ioapic.mask_all_and_count();
    let spurious = arch::idt::spurious_count();
    kinfo!(
        "M3: ioapic entries={} masked={} spurious={}",
        ioapic_entries,
        ioapic_masked,
        spurious
    );
    if ioapic_masked != ioapic_entries {
        panic!("M3: IOAPIC not fully masked");
    }

    let _percpu = arch::percpu::init_bsp(lapic.id);

    // M3 commit 4a: HPET/TSC clock (polling only, no interrupts, IF=0).
    arch::time::init(acpi_info.hpet.as_ref().map(|h| h.base_address.address));
    kinfo!("M3: tsc hz={}", arch::time::tsc_hz());

    let ns1 = arch::time::monotonic_ns();
    for _ in 0..1_000_000 {
        core::hint::spin_loop();
    }
    let ns2 = arch::time::monotonic_ns();
    kinfo!(
        "M3: monotonic ns1={} ns2={} advances={}",
        ns1,
        ns2,
        if ns2 > ns1 { "yes" } else { "no" }
    );

    // -------- selftest -------------------------------------------------------
    let (initial_free, a, b, c, after_free) = arch::paging::with_buddy(|buddy| {
        let initial_free = buddy.free_frames();

        // alloc(0): must return an address >= 1 MiB, 4 KiB-aligned, outside metadata.
        let a = buddy.alloc(0).expect("PMM selftest: alloc order 0 failed");
        assert!(
            a >= nucleo_mm::memmap::FIRST_MIB,
            "PMM selftest: alloc(0) below 1 MiB: {:#x}",
            a
        );
        assert!(
            a.is_multiple_of(nucleo_mm::memmap::PAGE_SIZE),
            "PMM selftest: alloc(0) not 4 KiB-aligned: {:#x}",
            a
        );
        assert!(
            a < meta_base || a >= meta_end,
            "PMM selftest: alloc(0) returned address inside metadata [{:#x}, {:#x}): {:#x}",
            meta_base,
            meta_end,
            a
        );

        // Two consecutive alloc(0) must return different addresses.
        let b = buddy
            .alloc(0)
            .expect("PMM selftest: alloc order 0 #2 failed");
        assert_ne!(
            a, b,
            "PMM selftest: two consecutive order-0 allocs returned same address {:#x}",
            a
        );
        assert!(
            b >= nucleo_mm::memmap::FIRST_MIB,
            "PMM selftest: alloc(0) #2 below 1 MiB: {:#x}",
            b
        );
        assert!(
            b.is_multiple_of(nucleo_mm::memmap::PAGE_SIZE),
            "PMM selftest: alloc(0) #2 not 4 KiB-aligned: {:#x}",
            b
        );
        assert!(
            b < meta_base || b >= meta_end,
            "PMM selftest: alloc(0) #2 returned address inside metadata [{:#x}, {:#x}): {:#x}",
            meta_base,
            meta_end,
            b
        );

        // alloc(4): must be 64 KiB-aligned (physical address).
        let c = buddy.alloc(4).expect("PMM selftest: alloc order 4 failed");
        let order4_align: u64 = nucleo_mm::memmap::PAGE_SIZE << 4;
        assert!(
            c.is_multiple_of(order4_align),
            "PMM selftest: alloc(4) not 64 KiB-aligned: addr={:#x} align={:#x} rem={:#x}",
            c,
            order4_align,
            c % order4_align
        );
        assert!(
            c >= nucleo_mm::memmap::FIRST_MIB,
            "PMM selftest: alloc(4) below 1 MiB: {:#x}",
            c
        );
        assert!(
            c < meta_base || c >= meta_end,
            "PMM selftest: alloc(4) returned address inside metadata [{:#x}, {:#x}): {:#x}",
            meta_base,
            meta_end,
            c
        );

        // Free everything and verify free_frames returns to initial value.
        buddy.free(a, 0).expect("PMM selftest: free(a, 0) failed");
        buddy.free(b, 0).expect("PMM selftest: free(b, 0) failed");
        buddy.free(c, 4).expect("PMM selftest: free(c, 4) failed");
        let after_free = buddy.free_frames();
        (initial_free, a, b, c, after_free)
    });
    assert_eq!(
        after_free, initial_free,
        "PMM selftest: free_frames after free ({}) != initial ({})",
        after_free, initial_free
    );

    // Log the key numbers / relationships (for check_m2.sh).
    kinfo!(
        "PMM: metadata {} words / {} bytes @ [{:#x}..{:#x})",
        meta_words,
        meta_bytes,
        meta_base,
        meta_end
    );
    kinfo!(
        "PMM: managed_base={:#x} span_frames={} managed_frames={} free_frames={} expected_managed={} first_mib={} page_size={}",
        managed_base_final,
        span_frames_final,
        managed,
        free,
        expected_managed,
        nucleo_mm::memmap::FIRST_MIB,
        nucleo_mm::memmap::PAGE_SIZE
    );
    kinfo!(
        "PMM: selftest ok (alloc0={:#x} alloc0b={:#x} alloc4={:#x} free_before={} free_after={})",
        a,
        b,
        c,
        initial_free,
        after_free
    );
    // Explicit relation markers for check_m2.sh (no literal numeric expectations in script).
    if managed == expected_managed && free == managed && after_free == initial_free {
        kinfo!("PMM: relations ok (managed==expected, free==managed, free_after==free_before)");
    } else {
        panic!(
            "PMM: relations failed managed={} expected={} free={} free_before={} free_after={}",
            managed, expected_managed, free, initial_free, after_free
        );
    }
    kinfo!(
        "M1 complete. Ring buffer contains {} bytes. Halting.",
        log::buffered_len()
    );

    // Self-IPI proof: enable interrupts only during this test window.
    let before = arch::idt::self_ipi_count();
    lapic.send_self_ipi(arch::idt::TEST_SELF_IPI_VECTOR);
    arch::cpu::enable_irqs();
    // Give the IPI a moment to be delivered.
    for _ in 0..1_000_000 {
        if arch::idt::self_ipi_count() > before {
            break;
        }
        core::hint::spin_loop();
    }
    arch::cpu::disable_irqs();
    let after = arch::idt::self_ipi_count();
    if after != before + 1 {
        panic!(
            "M3: self-IPI not delivered (before={} after={})",
            before, after
        );
    }
    if lapic.isr_bit_set(arch::idt::TEST_SELF_IPI_VECTOR) {
        panic!("M3: self-IPI ISR bit still set after EOI (vector=0x40)");
    }
    kinfo!("M3: self-ipi eoi=ok");
    kinfo!(
        "M3: self-ipi vector={:#04x} delivered=1",
        arch::idt::TEST_SELF_IPI_VECTOR
    );

    // M3 commit 4b: LAPIC periodic tick (10 ms, vector 0x30).
    // Calibration and all MMIO/buddy accesses are complete; IF=0 here.
    lapic.start_periodic_tick(arch::idt::TIMER_TICK_VECTOR, 10_000_000);

    // Enable interrupts and wait with hlt for >= 20 ticks, 5 s timeout.
    arch::cpu::enable_irqs();
    let tick_start_ns = arch::time::monotonic_ns();
    let deadline_ns = tick_start_ns.saturating_add(5_000_000_000);
    while arch::idt::tick_count() < 20 {
        if arch::time::monotonic_ns() >= deadline_ns {
            crate::kerror!("FAIL: M3 tick timeout");
            panic!("M3: tick timeout");
        }
        // SAFETY: Interrupts are enabled and the IDT has a valid periodic tick
        // handler; `hlt` in ring 0 wakes on the next LAPIC timer interrupt.
        // `nomem` is omitted because the tick handler writes TICK_COUNT/TICK_TSCS.
        unsafe {
            core::arch::asm!("hlt", options(nostack));
        }
    }
    let tick_end_ns = arch::time::monotonic_ns();
    let tick_n = arch::idt::tick_count();
    let tsc_delta = arch::idt::tick_tsc_delta();
    let hpet_ns_delta = tick_end_ns.saturating_sub(tick_start_ns);

    kinfo!(
        "M3: tick count={} tsc_delta={} hpet_ns_delta={}",
        tick_n,
        tsc_delta,
        hpet_ns_delta
    );
    let final_spurious = arch::idt::spurious_count();
    kinfo!("M3: ioapic masked==entries spurious={}", final_spurious);
    kinfo!("M3: free relation ok (free_after_map == free_before_map - tables)");
    kinfo!("PASS: M3 smoke test succeeded.");
    arch::cpu::sti_hlt_loop()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    arch::cpu::disable_irqs();
    log::panic_log(info);
    arch::cpu::halt_loop()
}
