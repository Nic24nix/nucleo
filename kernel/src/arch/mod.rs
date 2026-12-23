//! Architecture abstraction layer.
//!
//! Designed so `x86_64` is implemented today while keeping core kernel code
//! independent of architecture specifics for a future `aarch64` port.

#[cfg(target_arch = "x86_64")]
mod x86_64;

#[cfg(target_arch = "x86_64")]
pub use self::x86_64::{
    acpi, cpu, idt, init_early, ioapic, lapic, paging, percpu, pic, serial, time, ARCH_NAME,
};

#[cfg(not(target_arch = "x86_64"))]
compile_error!("Unsupported target architecture (only x86_64 is currently implemented).");

/// Maximum number of memory map regions copied into early static storage.
pub const MAX_MEMMAP_ENTRIES: usize = 128;

/// Architecture-neutral classification of physical memory regions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemRegionKind {
    /// Free RAM usable by the physical memory manager.
    Usable,
    /// Reserved by firmware/hardware; never allocate.
    Reserved,
    /// ACPI tables reclaimable after parsing.
    AcpiReclaimable,
    /// ACPI non-volatile storage; never allocate.
    AcpiNvs,
    /// Faulty memory; never allocate or map.
    BadMemory,
    /// Used by bootloader structures; reclaim only after own PML4/stack and copies.
    BootloaderReclaimable,
    /// Occupied by kernel image and boot modules.
    ExecutableAndModules,
    /// Linear video framebuffer memory.
    Framebuffer,
    /// Unrecognized firmware memory type.
    Unknown,
}

/// A single physical memory region normalized from bootloader data.
#[derive(Clone, Copy, Debug)]
pub struct MemRegion {
    /// Start physical address.
    pub base: u64,
    /// Length in bytes.
    pub length: u64,
    /// Region classification.
    pub kind: MemRegionKind,
}

impl MemRegion {
    /// Empty sentinel entry.
    pub const fn empty() -> Self {
        Self {
            base: 0,
            length: 0,
            kind: MemRegionKind::Unknown,
        }
    }
}

/// Linear RGB framebuffer description from the bootloader.
#[derive(Clone, Copy, Debug)]
pub struct FramebufferInfo {
    /// Virtual address of the framebuffer (mapped via HHDM at boot).
    pub addr: u64,
    /// Width in pixels.
    pub width: u64,
    /// Height in pixels.
    pub height: u64,
    /// Bytes per scanline.
    pub pitch: u64,
    /// Bits per pixel.
    pub bpp: u16,
}

/// Boot module descriptor (e.g., `initramfs` cpio archive).
#[derive(Clone, Copy, Debug)]
pub struct ModuleInfo<'a> {
    /// Virtual start address of the module data.
    pub addr: u64,
    /// Length in bytes.
    pub size: u64,
    /// Module string/command line provided by the bootloader.
    pub cmdline: &'a str,
}

/// Architecture-neutral boot information passed to `kernel_main`.
pub struct BootInfo<'a> {
    /// Dynamic Higher-Half Direct Map offset provided by the bootloader.
    pub hhdm_offset: u64,
    /// Physical base address where the kernel image was loaded, if reported.
    pub kernel_phys_base: Option<u64>,
    /// Virtual base address where the kernel image was mapped, if reported.
    pub kernel_virt_base: Option<u64>,
    /// Physical address of the ACPI RSDP (Base Revision 3 semantics).
    pub rsdp_phys: Option<u64>,
    /// Kernel command line UTF-8 slice, if provided.
    pub cmdline: Option<&'a str>,
    /// Primary linear framebuffer, if provided.
    pub framebuffer: Option<FramebufferInfo>,
    /// Initramfs boot module, if provided.
    pub initramfs: Option<ModuleInfo<'a>>,
    /// Copied memory map entries.
    pub memmap_entries: [MemRegion; MAX_MEMMAP_ENTRIES],
    /// Number of valid entries in `memmap_entries`.
    pub memmap_len: usize,
}

impl<'a> BootInfo<'a> {
    /// Returns a slice of the valid memory map entries.
    pub fn memmap(&self) -> &[MemRegion] {
        &self.memmap_entries[..self.memmap_len]
    }
}
