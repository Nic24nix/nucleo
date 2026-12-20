//! Limine Base Revision 3 boot protocol implementation and `_start` entry point.
//!
//! All request IDs match the official `limine-protocol` header (`limine.h`).
//! Under Base Revision 3:
//! - The bootloader pushes a `0` return address onto the entry stack
//!   (`RSP % 16 == 8`), so `_start` switches immediately to a 16-byte-aligned
//!   bootstrap stack in `.bss`.
//! - The HHDM offset is always read dynamically from the response (never hardcoded).
//! - The HHDM only maps `USABLE`, `BOOTLOADER_RECLAIMABLE`,
//!   `EXECUTABLE_AND_MODULES`, and `FRAMEBUFFER`.
//! - The ACPI RSDP address is returned as a **physical** address.

use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::ffi::CStr;
use core::mem::size_of;
use core::ptr;

use crate::arch::{
    BootInfo, FramebufferInfo, MemRegion, MemRegionKind, ModuleInfo, MAX_MEMMAP_ENTRIES,
};

const LIMINE_COMMON_MAGIC_0: u64 = 0xc7b1_dd30_df4c_8b88;
const LIMINE_COMMON_MAGIC_1: u64 = 0x0a82_e883_a194_f07b;

const LIMINE_PAGING_MODE_X86_64_4LVL: u64 = 0;

const LIMINE_MEMMAP_USABLE: u64 = 0;
const LIMINE_MEMMAP_RESERVED: u64 = 1;
const LIMINE_MEMMAP_ACPI_RECLAIMABLE: u64 = 2;
const LIMINE_MEMMAP_ACPI_NVS: u64 = 3;
const LIMINE_MEMMAP_BAD_MEMORY: u64 = 4;
const LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE: u64 = 5;
const LIMINE_MEMMAP_EXECUTABLE_AND_MODULES: u64 = 6;
const LIMINE_MEMMAP_FRAMEBUFFER: u64 = 7;

const BOOT_STACK_SIZE: usize = 64 * 1024;

#[repr(C, align(16))]
struct BootStack([u8; BOOT_STACK_SIZE]);

#[link_section = ".bss"]
static BOOT_STACK: SyncCell<BootStack> = SyncCell(UnsafeCell::new(BootStack([0; BOOT_STACK_SIZE])));

/// Minimal `Sync` wrapper around `UnsafeCell` for linker-placed statics.
#[repr(transparent)]
struct SyncCell<T>(UnsafeCell<T>);

// SAFETY: Limine request statics are written only by the single-threaded
// bootloader prior to `_start` and read via `read_volatile` afterwards.
unsafe impl<T> Sync for SyncCell<T> {}

#[link_section = ".limine_requests_start"]
#[used]
static REQUESTS_START_MARKER: [u64; 4] = [
    0xf6b8_f4b3_9de7_d1ae,
    0xfab9_1a69_40fc_b9cf,
    0x785c_6ed0_15d3_e316,
    0x181e_920a_7852_b9d9,
];

#[link_section = ".limine_requests"]
#[used]
static BASE_REVISION: SyncCell<[u64; 3]> = SyncCell(UnsafeCell::new([
    0xf956_2b2d_5c95_a6c8,
    0x6a7b_3849_4453_6bdc,
    3,
]));

#[repr(C)]
struct PagingModeRequest {
    id: [u64; 4],
    revision: u64,
    response: *const PagingModeResponse,
    mode: u64,
    max_mode: u64,
    min_mode: u64,
}

#[repr(C)]
struct PagingModeResponse {
    _revision: u64,
    _mode: u64,
}

#[link_section = ".limine_requests"]
#[used]
static PAGING_MODE_REQUEST: SyncCell<PagingModeRequest> =
    SyncCell(UnsafeCell::new(PagingModeRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0x95c1_a0ed_ab09_44cb,
            0xa4e5_cb38_42f7_488a,
        ],
        revision: 0,
        response: ptr::null(),
        mode: LIMINE_PAGING_MODE_X86_64_4LVL,
        max_mode: LIMINE_PAGING_MODE_X86_64_4LVL,
        min_mode: LIMINE_PAGING_MODE_X86_64_4LVL,
    }));

#[repr(C)]
struct StackSizeRequest {
    id: [u64; 4],
    revision: u64,
    response: *const u8,
    stack_size: u64,
}

#[link_section = ".limine_requests"]
#[used]
static STACK_SIZE_REQUEST: SyncCell<StackSizeRequest> =
    SyncCell(UnsafeCell::new(StackSizeRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0x224e_f046_0a8e_8926,
            0xe1cb_0fc2_5f46_ea3d,
        ],
        revision: 0,
        response: ptr::null(),
        stack_size: BOOT_STACK_SIZE as u64,
    }));

#[repr(C)]
struct HhdmRequest {
    id: [u64; 4],
    revision: u64,
    response: *const HhdmResponse,
}

#[repr(C)]
struct HhdmResponse {
    _revision: u64,
    offset: u64,
}

#[link_section = ".limine_requests"]
#[used]
static HHDM_REQUEST: SyncCell<HhdmRequest> = SyncCell(UnsafeCell::new(HhdmRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0x48dc_f1cb_8ad2_b852,
        0x6398_4e95_9a98_244b,
    ],
    revision: 0,
    response: ptr::null(),
}));

#[repr(C)]
struct MemmapRequest {
    id: [u64; 4],
    revision: u64,
    response: *const MemmapResponse,
}

#[repr(C)]
struct MemmapResponse {
    _revision: u64,
    entry_count: u64,
    entries: *const *const MemmapEntry,
}

#[repr(C)]
struct MemmapEntry {
    base: u64,
    length: u64,
    kind: u64,
}

#[link_section = ".limine_requests"]
#[used]
static MEMMAP_REQUEST: SyncCell<MemmapRequest> = SyncCell(UnsafeCell::new(MemmapRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0x67cf_3d9d_378a_806f,
        0xe304_acdf_c50c_3c62,
    ],
    revision: 0,
    response: ptr::null(),
}));

#[repr(C)]
struct ExecutableAddressRequest {
    id: [u64; 4],
    revision: u64,
    response: *const ExecutableAddressResponse,
}

#[repr(C)]
struct ExecutableAddressResponse {
    _revision: u64,
    physical_base: u64,
    virtual_base: u64,
}

#[link_section = ".limine_requests"]
#[used]
static EXEC_ADDRESS_REQUEST: SyncCell<ExecutableAddressRequest> =
    SyncCell(UnsafeCell::new(ExecutableAddressRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0x71ba_7686_3cc5_5f63,
            0xb264_4a48_c516_a487,
        ],
        revision: 0,
        response: ptr::null(),
    }));

#[repr(C)]
struct ExecutableCmdlineRequest {
    id: [u64; 4],
    revision: u64,
    response: *const ExecutableCmdlineResponse,
}

#[repr(C)]
struct ExecutableCmdlineResponse {
    _revision: u64,
    cmdline: *const core::ffi::c_char,
}

#[link_section = ".limine_requests"]
#[used]
static EXEC_CMDLINE_REQUEST: SyncCell<ExecutableCmdlineRequest> =
    SyncCell(UnsafeCell::new(ExecutableCmdlineRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0x4b16_1536_e598_651e,
            0xb390_ad4a_2f1f_303a,
        ],
        revision: 0,
        response: ptr::null(),
    }));

#[repr(C)]
struct ModuleRequest {
    id: [u64; 4],
    revision: u64,
    response: *const ModuleResponse,
}

#[repr(C)]
struct ModuleResponse {
    _revision: u64,
    module_count: u64,
    modules: *const *const LimineFile,
}

#[repr(C)]
struct LimineFile {
    _revision: u64,
    address: *const u8,
    size: u64,
    _path: *const core::ffi::c_char,
    string: *const core::ffi::c_char,
}

#[link_section = ".limine_requests"]
#[used]
static MODULE_REQUEST: SyncCell<ModuleRequest> = SyncCell(UnsafeCell::new(ModuleRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0x3e7e_2797_02be_32af,
        0xca1c_4f3b_d128_0cee,
    ],
    revision: 0,
    response: ptr::null(),
}));

#[repr(C)]
struct FramebufferRequest {
    id: [u64; 4],
    revision: u64,
    response: *const FramebufferResponse,
}

#[repr(C)]
struct FramebufferResponse {
    _revision: u64,
    framebuffer_count: u64,
    framebuffers: *const *const LimineFramebuffer,
}

#[repr(C)]
struct LimineFramebuffer {
    address: *mut u8,
    width: u64,
    height: u64,
    pitch: u64,
    bpp: u16,
}

#[link_section = ".limine_requests"]
#[used]
static FRAMEBUFFER_REQUEST: SyncCell<FramebufferRequest> =
    SyncCell(UnsafeCell::new(FramebufferRequest {
        id: [
            LIMINE_COMMON_MAGIC_0,
            LIMINE_COMMON_MAGIC_1,
            0x9d58_27dc_d881_dd75,
            0xa314_8604_f6fa_b11b,
        ],
        revision: 0,
        response: ptr::null(),
    }));

#[repr(C)]
struct RsdpRequest {
    id: [u64; 4],
    revision: u64,
    response: *const RsdpResponse,
}

#[repr(C)]
struct RsdpResponse {
    _revision: u64,
    address: *const u8,
}

#[link_section = ".limine_requests"]
#[used]
static RSDP_REQUEST: SyncCell<RsdpRequest> = SyncCell(UnsafeCell::new(RsdpRequest {
    id: [
        LIMINE_COMMON_MAGIC_0,
        LIMINE_COMMON_MAGIC_1,
        0xc5e7_7b6b_397e_7b43,
        0x2763_7845_accd_cf3c,
    ],
    revision: 0,
    response: ptr::null(),
}));

#[link_section = ".limine_requests_end"]
#[used]
static REQUESTS_END_MARKER: [u64; 2] = [0xadc0_e053_1bb1_0d03, 0x9572_709f_3176_4c62];

// Entry stub:
// Limine pushes a return address of `0`, leaving RSP % 16 == 8.
// Disable interrupts, clear DF, switch to our 16-byte-aligned `.bss` stack,
// zero RBP to terminate stack traces, and call `kernel_entry`.
global_asm!(
    ".global _start",
    "_start:",
    "    cli",
    "    cld",
    "    lea rsp, [rip + {stack} + {stack_size}]",
    "    xor rbp, rbp",
    "    call {entry}",
    "1:",
    "    cli",
    "    hlt",
    "    jmp 1b",
    stack = sym BOOT_STACK,
    stack_size = const BOOT_STACK_SIZE,
    entry = sym kernel_entry,
);

/// Rust entry point invoked from `_start` with an aligned bootstrap stack.
#[no_mangle]
extern "C" fn kernel_entry() -> ! {
    // Reference markers and optional requests so they remain alive in release builds.
    let _ = (
        REQUESTS_START_MARKER[0],
        REQUESTS_END_MARKER[0],
        &STACK_SIZE_REQUEST,
        &PAGING_MODE_REQUEST,
    );

    // SAFETY: Bootloader writes `BASE_REVISION[2] = 0` when Base Revision 3 is supported.
    let rev_word = unsafe { ptr::read_volatile(&(*BASE_REVISION.0.get())[2]) };
    if rev_word != 0 {
        super::serial::init();
        super::serial::write_str("[ERROR][cpu0] Limine base revision 3 not supported!\n");
        super::cpu::halt_loop();
    }

    let boot_info = parse_boot_info();
    crate::kernel_main(&boot_info)
}

fn parse_boot_info() -> BootInfo<'static> {
    // SAFETY: Reading bootloader-populated response pointers via `read_volatile`.
    // In M1, `BootloaderReclaimable` memory has not been reclaimed yet, so all
    // pointed-to structures remain mapped and valid.
    let hhdm_offset = unsafe {
        let resp = ptr::read_volatile(&(*HHDM_REQUEST.0.get()).response);
        if resp.is_null() {
            super::serial::init();
            super::serial::write_str("[ERROR][cpu0] Missing Limine HHDM response!\n");
            super::cpu::halt_loop();
        }
        (*resp).offset
    };

    let (kernel_phys_base, kernel_virt_base) = unsafe {
        let resp = ptr::read_volatile(&(*EXEC_ADDRESS_REQUEST.0.get()).response);
        if resp.is_null() {
            (None, None)
        } else {
            (Some((*resp).physical_base), Some((*resp).virtual_base))
        }
    };

    // Base Revision 3 returns the RSDP address as a **physical** address.
    let rsdp_phys = unsafe {
        let resp = ptr::read_volatile(&(*RSDP_REQUEST.0.get()).response);
        if resp.is_null() || (*resp).address.is_null() {
            None
        } else {
            Some((*resp).address as u64)
        }
    };

    let cmdline = unsafe {
        let resp = ptr::read_volatile(&(*EXEC_CMDLINE_REQUEST.0.get()).response);
        if resp.is_null() {
            None
        } else {
            cstr_ptr_to_str((*resp).cmdline)
        }
    };

    let framebuffer = unsafe {
        let resp = ptr::read_volatile(&(*FRAMEBUFFER_REQUEST.0.get()).response);
        if resp.is_null() || (*resp).framebuffer_count == 0 || (*resp).framebuffers.is_null() {
            None
        } else {
            let fb_ptr = *(*resp).framebuffers;
            if fb_ptr.is_null() {
                None
            } else {
                let fb = &*fb_ptr;
                Some(FramebufferInfo {
                    addr: fb.address as u64,
                    width: fb.width,
                    height: fb.height,
                    pitch: fb.pitch,
                    bpp: fb.bpp,
                })
            }
        }
    };

    let initramfs = unsafe {
        let resp = ptr::read_volatile(&(*MODULE_REQUEST.0.get()).response);
        if resp.is_null() || (*resp).module_count == 0 || (*resp).modules.is_null() {
            None
        } else {
            let count = (*resp).module_count as usize;
            let mut chosen: Option<ModuleInfo<'static>> = None;
            for idx in 0..count {
                let file_ptr = *(*resp).modules.add(idx);
                if file_ptr.is_null() {
                    continue;
                }
                let file = &*file_ptr;
                let mod_cmdline = cstr_ptr_to_str(file.string).unwrap_or("");
                let info = ModuleInfo {
                    addr: file.address as u64,
                    size: file.size,
                    cmdline: mod_cmdline,
                };
                if mod_cmdline.contains("initramfs") || chosen.is_none() {
                    chosen = Some(info);
                    if mod_cmdline.contains("initramfs") {
                        break;
                    }
                }
            }
            chosen
        }
    };

    let mut memmap_entries = [MemRegion::empty(); MAX_MEMMAP_ENTRIES];
    let mut memmap_len = 0usize;
    unsafe {
        let resp = ptr::read_volatile(&(*MEMMAP_REQUEST.0.get()).response);
        if !resp.is_null() && !(*resp).entries.is_null() {
            let count = (*resp).entry_count as usize;
            for idx in 0..count {
                if memmap_len >= MAX_MEMMAP_ENTRIES {
                    break;
                }
                let entry_ptr = *(*resp).entries.add(idx);
                if entry_ptr.is_null() {
                    continue;
                }
                let entry = &*entry_ptr;
                let kind = match entry.kind {
                    LIMINE_MEMMAP_USABLE => MemRegionKind::Usable,
                    LIMINE_MEMMAP_RESERVED => MemRegionKind::Reserved,
                    LIMINE_MEMMAP_ACPI_RECLAIMABLE => MemRegionKind::AcpiReclaimable,
                    LIMINE_MEMMAP_ACPI_NVS => MemRegionKind::AcpiNvs,
                    LIMINE_MEMMAP_BAD_MEMORY => MemRegionKind::BadMemory,
                    LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE => MemRegionKind::BootloaderReclaimable,
                    LIMINE_MEMMAP_EXECUTABLE_AND_MODULES => MemRegionKind::ExecutableAndModules,
                    LIMINE_MEMMAP_FRAMEBUFFER => MemRegionKind::Framebuffer,
                    _ => MemRegionKind::Unknown,
                };
                memmap_entries[memmap_len] = MemRegion {
                    base: entry.base,
                    length: entry.length,
                    kind,
                };
                memmap_len += 1;
            }
        }
    }

    BootInfo {
        hhdm_offset,
        kernel_phys_base,
        kernel_virt_base,
        rsdp_phys,
        cmdline,
        framebuffer,
        initramfs,
        memmap_entries,
        memmap_len,
    }
}

/// Returns the virtual range of the bootstrap stack currently in use.
pub fn boot_stack_range() -> (u64, usize) {
    (core::ptr::addr_of!(BOOT_STACK) as u64, BOOT_STACK_SIZE)
}

fn note_response<T>(slot: *const *const T, min: &mut u64, max: &mut u64) {
    // SAFETY: `slot` is the `response` field of a `#[used]` Limine request in
    // `.limine_requests`; the bootloader wrote it before `_start`, and the
    // request is never modified afterwards. Volatile read is non-destructive.
    let ptr = unsafe { ptr::read_volatile(slot) };
    if ptr.is_null() {
        return;
    }
    let start = ptr as u64;
    let end = start.saturating_add(size_of::<T>() as u64);
    *min = (*min).min(start);
    *max = (*max).max(end);
}

/// Returns one virtual range covering all non-null Limine response structures.
///
/// The range is in the bootloader's HHDM address space; M3 maps it explicitly
/// in the kernel-owned PML4 because Base Revision 3 does not promise that
/// response memory survives beyond the boot protocol structures.
pub fn limine_response_range() -> Option<(u64, u64)> {
    let mut min = u64::MAX;
    let mut max = 0u64;
    // SAFETY: Each request static is live for the kernel lifetime, and taking
    // the address of its `response` field does not dereference the pointer.
    // `note_response` performs the volatile read with its own safety argument.
    unsafe {
        note_response(&(*PAGING_MODE_REQUEST.0.get()).response, &mut min, &mut max);
        note_response(&(*STACK_SIZE_REQUEST.0.get()).response, &mut min, &mut max);
        note_response(&(*HHDM_REQUEST.0.get()).response, &mut min, &mut max);
        note_response(&(*MEMMAP_REQUEST.0.get()).response, &mut min, &mut max);
        note_response(
            &(*EXEC_ADDRESS_REQUEST.0.get()).response,
            &mut min,
            &mut max,
        );
        note_response(
            &(*EXEC_CMDLINE_REQUEST.0.get()).response,
            &mut min,
            &mut max,
        );
        note_response(&(*MODULE_REQUEST.0.get()).response, &mut min, &mut max);
        note_response(&(*FRAMEBUFFER_REQUEST.0.get()).response, &mut min, &mut max);
        note_response(&(*RSDP_REQUEST.0.get()).response, &mut min, &mut max);
    }
    (max > min).then_some((min, max))
}

/// Converts a NUL-terminated bootloader C string pointer into `&'static str`.
///
/// # Safety
/// `ptr` must be either null or point to a valid, NUL-terminated string in
/// bootloader memory that remains live for `'static` (in M2, strings needed
/// beyond reclaim are copied into kernel storage).
unsafe fn cstr_ptr_to_str(ptr: *const core::ffi::c_char) -> Option<&'static str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` points to a valid NUL-terminated string.
    let cstr = unsafe { CStr::from_ptr(ptr) };
    cstr.to_str().ok()
}
