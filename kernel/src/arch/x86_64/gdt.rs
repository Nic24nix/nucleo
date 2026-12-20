//! Global Descriptor Table (`GDT`) for `x86_64`.
//!
//! Layout is ordered specifically for AMD64 `SYSRETQ`:
//! - `0x00`: Null
//! - `0x08`: Kernel Code (64-bit, ring 0)
//! - `0x10`: Kernel Data (ring 0)
//! - `0x18`: User Data (ring 3)
//! - `0x20`: User Code (64-bit, ring 3)
//! - `0x28`: 64-bit TSS (occupies two 8-byte slots)

use core::arch::asm;
use core::cell::UnsafeCell;
use core::mem::size_of;

/// Selector for 64-bit kernel code (ring 0).
pub const KERNEL_CODE_SEL: u16 = 0x08;
/// Selector for kernel data (ring 0).
pub const KERNEL_DATA_SEL: u16 = 0x10;
/// Selector for 64-bit TSS.
pub const TSS_SEL: u16 = 0x28;

#[repr(C, align(16))]
struct GdtTable {
    entries: [u64; 7],
}

#[repr(C, packed)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

struct SyncCell<T>(UnsafeCell<T>);

// SAFETY: Accessed exclusively during single-CPU early initialization in M1.
unsafe impl<T> Sync for SyncCell<T> {}

static GDT: SyncCell<GdtTable> = SyncCell(UnsafeCell::new(GdtTable {
    entries: [
        0x0000_0000_0000_0000, // 0x00: Null
        0x00AF_9A00_0000_FFFF, // 0x08: Kernel Code 64-bit (DPL 0, L=1, P=1, RX)
        0x00CF_9200_0000_FFFF, // 0x10: Kernel Data (DPL 0, P=1, RW)
        0x00CF_F200_0000_FFFF, // 0x18: User Data (DPL 3, P=1, RW)
        0x00AF_FA00_0000_FFFF, // 0x20: User Code 64-bit (DPL 3, L=1, P=1, RX)
        0x0000_0000_0000_0000, // 0x28: TSS low qword (filled at runtime)
        0x0000_0000_0000_0000, // 0x30: TSS high qword (filled at runtime)
    ],
}));

/// Returns the virtual range occupied by the GDT.
pub fn range() -> (u64, usize) {
    (core::ptr::addr_of!(GDT) as u64, size_of::<GdtTable>())
}

/// Writes the 64-bit TSS descriptor, loads the GDT, reloads segment registers,
/// and loads the Task Register (`TR`).
pub fn init(tss_base: u64) {
    let limit = super::tss::tss_limit() as u64;
    let tss_low = (limit & 0xFFFF)
        | ((tss_base & 0x00FF_FFFF) << 16)
        | (0x89u64 << 40) // Present = 1, DPL = 0, Type = 0x9 (64-bit available TSS)
        | (((limit >> 16) & 0xF) << 48)
        | (((tss_base >> 24) & 0xFF) << 56);
    let tss_high = tss_base >> 32;

    // SAFETY: Single-CPU early init; `GDT` is `'static` and 16-byte aligned.
    unsafe {
        let gdt = &mut *GDT.0.get();
        gdt.entries[5] = tss_low;
        gdt.entries[6] = tss_high;

        let gdtr = DescriptorTablePointer {
            limit: (size_of::<GdtTable>() - 1) as u16,
            base: gdt as *const GdtTable as u64,
        };

        asm!(
            "lgdt [{gdtr}]",
            // Reload CS via far return (retfq).
            "push {kcs}",
            "lea rax, [rip + 2f]",
            "push rax",
            "retfq",
            "2:",
            // Reload data/stack segment registers.
            "mov ds, {kds:x}",
            "mov es, {kds:x}",
            "mov fs, {kds:x}",
            "mov gs, {kds:x}",
            "mov ss, {kds:x}",
            // Load task register with TSS selector.
            "ltr {tss:x}",
            gdtr = in(reg) &gdtr,
            kcs = const KERNEL_CODE_SEL as u64,
            kds = in(reg) KERNEL_DATA_SEL,
            tss = in(reg) TSS_SEL,
            out("rax") _,
            options(preserves_flags)
        );
    }
}
