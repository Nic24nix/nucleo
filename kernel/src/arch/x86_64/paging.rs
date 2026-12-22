//! Kernel-owned paging setup for M3.
//!
//! The bootloader PML4 remains active while the new tables are built. All
//! intermediate frames come from the M2 buddy and are written through the
//! bootloader HHDM. M3 intentionally never frees those frames; the leak is
//! logged explicitly and will be reclaimed in a later milestone.

use core::cell::UnsafeCell;
use core::ptr;

use nucleo_mm::buddy::BuddyAllocator;
use nucleo_mm::memmap::{align_down, align_up, PAGE_SIZE};
use nucleo_mm::paging::{
    map_range, pat_bits_for, MapOp, MapRequest, OpSink, PageFlags, PageSizePolicy, PatBits,
    PatMemoryType, TableAccess,
};

use super::{boot, cpu, gdt, idt, tss};
use crate::arch::{BootInfo, MemRegionKind};
use crate::klib::log;
use crate::{kdebug, kinfo};

const PML4_ENTRIES: usize = 512;
const MAX_PLAN: usize = 192;

#[repr(C, align(4096))]
struct PageTable([u64; PML4_ENTRIES]);

struct SyncCell<T>(UnsafeCell<T>);

// SAFETY: Accessed only on the single BSP during early boot / single-CPU M3.
// No APs are started and interrupts remain masked around critical uses.
unsafe impl<T> Sync for SyncCell<T> {}

#[link_section = ".bss"]
static PML4: SyncCell<PageTable> = SyncCell(UnsafeCell::new(PageTable([0; PML4_ENTRIES])));

struct PagingState {
    hhdm_offset: u64,
    root_phys: u64,
    uc: PatBits,
    mmio_next: u64,
    buddy: Option<BuddyAllocator<'static>>,
}

static STATE: SyncCell<PagingState> = SyncCell(UnsafeCell::new(PagingState {
    hhdm_offset: 0,
    root_phys: 0,
    uc: PatBits {
        write_through: false,
        cache_disable: false,
        pat: false,
    },
    mmio_next: 0,
    buddy: None,
}));

extern "C" {
    static __kernel_start: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __kernel_end: u8;
}

#[derive(Clone, Copy)]
struct RegionPlan {
    label: &'static str,
    va: u64,
    pa: u64,
    len: u64,
    flags: PageFlags,
    policy: PageSizePolicy,
}

impl RegionPlan {
    const EMPTY: Self = Self {
        label: "",
        va: 0,
        pa: 0,
        len: 0,
        flags: PageFlags {
            writable: false,
            user: false,
            write_through: false,
            cache_disable: false,
            pat: false,
            nx: false,
            huge: false,
        },
        policy: PageSizePolicy::Always4K,
    };
}

struct Plan {
    entries: [RegionPlan; MAX_PLAN],
    len: usize,
}

impl Plan {
    fn new() -> Self {
        Self {
            entries: [RegionPlan::EMPTY; MAX_PLAN],
            len: 0,
        }
    }

    fn push(&mut self, region: RegionPlan) {
        if region.len == 0 {
            return;
        }
        assert!(
            self.len < MAX_PLAN,
            "M3: paging plan exceeded {MAX_PLAN} regions"
        );
        self.entries[self.len] = region;
        self.len += 1;
    }

    fn as_slice(&self) -> &[RegionPlan] {
        &self.entries[..self.len]
    }
}

fn sym_addr(sym: *const u8) -> u64 {
    sym as u64
}

fn image_phys(va: u64, boot: &BootInfo<'_>) -> u64 {
    let virt_base = boot
        .kernel_virt_base
        .unwrap_or_else(|| panic!("M3: missing Limine executable virtual base"));
    let phys_base = boot
        .kernel_phys_base
        .unwrap_or_else(|| panic!("M3: missing Limine executable physical base"));
    if va < virt_base {
        panic!("M3: virtual address {:#018x} is below kernel image", va);
    }
    phys_base.checked_add(va - virt_base).unwrap_or_else(|| {
        panic!(
            "M3: kernel image physical address overflow for {:#018x}",
            va
        )
    })
}

fn pml4_phys(boot: &BootInfo<'_>) -> u64 {
    let virt = PML4.0.get() as u64;
    assert!(
        virt.is_multiple_of(PAGE_SIZE),
        "M3: static PML4 at {:#018x} is not 4 KiB aligned",
        virt
    );
    image_phys(virt, boot)
}

fn normal_flags(wb: PatBits, writable: bool, nx: bool) -> PageFlags {
    PageFlags {
        writable,
        user: false,
        write_through: wb.write_through,
        cache_disable: wb.cache_disable,
        pat: wb.pat,
        nx,
        huge: false,
    }
}

fn flags_text(flags: PageFlags) -> &'static str {
    match (flags.writable, flags.nx) {
        (true, true) => "RW-NX",
        (true, false) => "RW-X",
        (false, true) => "RO-NX",
        (false, false) => "RO-X",
    }
}

fn push_static(
    plan: &mut Plan,
    boot: &BootInfo<'_>,
    label: &'static str,
    virt: u64,
    len: usize,
    flags: PageFlags,
) {
    let start = align_down(virt, PAGE_SIZE);
    let end = virt
        .checked_add(len as u64)
        .and_then(|v| align_up(v, PAGE_SIZE))
        .unwrap_or_else(|| panic!("M3: static range overflow for {label}"));
    plan.push(RegionPlan {
        label,
        va: start,
        pa: image_phys(start, boot),
        len: end - start,
        flags,
        policy: PageSizePolicy::Always4K,
    });
}

fn build_plan(boot: &BootInfo<'_>, wb: PatBits) -> Plan {
    let mut plan = Plan::new();
    let rw = normal_flags(wb, true, true);
    let ro = normal_flags(wb, false, true);
    let rx = normal_flags(wb, false, false);

    let kernel_start = sym_addr(core::ptr::addr_of!(__kernel_start));
    let text_start = sym_addr(core::ptr::addr_of!(__text_start));
    let text_end = sym_addr(core::ptr::addr_of!(__text_end));
    let rodata_start = sym_addr(core::ptr::addr_of!(__rodata_start));
    let rodata_end = sym_addr(core::ptr::addr_of!(__rodata_end));
    let data_start = sym_addr(core::ptr::addr_of!(__data_start));
    let kernel_end = sym_addr(core::ptr::addr_of!(__kernel_end));

    assert!(kernel_start < text_start && text_start < text_end);
    assert!(text_end <= rodata_start && rodata_start < rodata_end);
    assert!(rodata_end <= data_start && data_start < kernel_end);

    for (label, start, end, flags) in [
        ("limine_requests", kernel_start, text_start, rw),
        (".text", text_start, text_end, rx),
        (".rodata", rodata_start, rodata_end, ro),
        (".data/.bss", data_start, kernel_end, rw),
    ] {
        plan.push(RegionPlan {
            label,
            va: start,
            pa: image_phys(start, boot),
            len: end - start,
            flags,
            policy: PageSizePolicy::Prefer2M,
        });
    }

    // Base Revision 3 maps only these four classes in the bootloader HHDM.
    // The framebuffer class is deliberately excluded from the kernel PML4.
    for region in boot.memmap() {
        let label = match region.kind {
            MemRegionKind::Usable => Some("hhdm:usable"),
            MemRegionKind::BootloaderReclaimable => Some("hhdm:bootloader-reclaimable"),
            MemRegionKind::ExecutableAndModules => Some("hhdm:executable-and-modules"),
            MemRegionKind::Framebuffer => {
                kinfo!(
                    "M3: map skip framebuffer HHDM [{:#018x}..{:#018x})",
                    region.base,
                    region.base.saturating_add(region.length)
                );
                None
            }
            _ => None,
        };
        let Some(label) = label else {
            continue;
        };
        let start_pa = align_down(region.base, PAGE_SIZE);
        let end_pa = match region
            .base
            .checked_add(region.length)
            .and_then(|end| align_up(end, PAGE_SIZE))
        {
            Some(end) => end,
            None => panic!(
                "M3: HHDM region overflow for {label}: {:#018x}",
                region.base
            ),
        };
        let va = boot
            .hhdm_offset
            .checked_add(start_pa)
            .unwrap_or_else(|| panic!("M3: HHDM virtual address overflow for {label}"));
        plan.push(RegionPlan {
            label,
            va,
            pa: start_pa,
            len: end_pa - start_pa,
            flags: rw,
            policy: PageSizePolicy::Prefer2M,
        });
    }

    let (stack_va, stack_len) = boot::boot_stack_range();
    push_static(&mut plan, boot, "boot stack", stack_va, stack_len, rw);
    push_static(&mut plan, boot, "GDT", gdt::range().0, gdt::range().1, rw);
    push_static(&mut plan, boot, "IDT", idt::range().0, idt::range().1, rw);
    push_static(
        &mut plan,
        boot,
        "TSS",
        tss::tss_range().0,
        tss::tss_range().1,
        rw,
    );
    for (idx, (va, len)) in tss::ist_ranges().into_iter().enumerate() {
        let label = match idx {
            0 => "IST1:#DF",
            1 => "IST2:#NMI",
            2 => "IST3:#MC",
            _ => "IST4:#PF",
        };
        push_static(&mut plan, boot, label, va, len, rw);
    }
    let (ring_va, ring_len) = log::ring_buffer_range();
    push_static(&mut plan, boot, "log ring", ring_va, ring_len, rw);

    if let Some((start, end)) = boot::limine_response_range() {
        let start = align_down(start, PAGE_SIZE);
        let end = align_up(end, PAGE_SIZE)
            .unwrap_or_else(|| panic!("M3: Limine response range overflow"));
        let pa = start
            .checked_sub(boot.hhdm_offset)
            .unwrap_or_else(|| panic!("M3: Limine response range is not in HHDM"));
        plan.push(RegionPlan {
            label: "limine responses",
            va: start,
            pa,
            len: end - start,
            flags: rw,
            policy: PageSizePolicy::Always4K,
        });
    }

    plan
}

struct TableCtx<'a, 'b> {
    hhdm: u64,
    buddy: &'a mut BuddyAllocator<'b>,
    tables: usize,
}

impl TableAccess for TableCtx<'_, '_> {
    fn read_entry(&self, table_phys: u64, index: usize) -> u64 {
        assert!(index < PML4_ENTRIES, "M3: page table index out of range");
        let addr = self
            .hhdm
            .checked_add(table_phys)
            .unwrap_or_else(|| panic!("M3: HHDM address overflow for table {:#018x}", table_phys));
        let entry = (addr as *const u64).wrapping_add(index);
        // SAFETY: `table_phys` is a 4 KiB frame owned by M3, and the Limine
        // HHDM maps all Usable/BootloaderReclaimable/ExecutableAndModules RAM
        // for the whole kernel lifetime. The index is bounded above, so the
        // read stays inside one 512-entry page table.
        unsafe { ptr::read_volatile(entry) }
    }

    fn alloc_table(&mut self) -> Option<u64> {
        let phys = self.buddy.alloc(0)?;
        self.tables += 1;
        Some(phys)
    }
}

struct HhdmSink {
    hhdm: u64,
}

impl OpSink for HhdmSink {
    fn apply(&mut self, ops: &[MapOp]) {
        for op in ops {
            match *op {
                MapOp::ZeroTable { phys } => {
                    let virt = self
                        .hhdm
                        .checked_add(phys)
                        .unwrap_or_else(|| panic!("M3: HHDM overflow zeroing {phys:#018x}"));
                    // SAFETY: `phys` is a freshly allocated 4 KiB buddy frame.
                    // The bootloader HHDM maps it at `virt`, and this is the
                    // only reference to the frame used to initialize it.
                    unsafe {
                        ptr::write_bytes(virt as *mut u8, 0, PAGE_SIZE as usize);
                    }
                }
                MapOp::Write {
                    table_phys,
                    index,
                    value,
                } => {
                    assert!(index < PML4_ENTRIES, "M3: page table index out of range");
                    let virt = self
                        .hhdm
                        .checked_add(table_phys)
                        .unwrap_or_else(|| panic!("M3: HHDM overflow writing {table_phys:#018x}"));
                    let entry = (virt as *mut u64).wrapping_add(index);
                    // SAFETY: `table_phys` is an M3-owned, zeroed page table;
                    // `index` is bounded and the HHDM maps the frame writably.
                    // No other reference aliases this entry while we write it.
                    unsafe {
                        ptr::write_volatile(entry, value);
                    }
                }
            }
        }
    }
}

fn proof_of_life(boot: &BootInfo<'_>, buddy: &mut BuddyAllocator<'_>) {
    let kernel_phys = boot
        .kernel_phys_base
        .unwrap_or_else(|| panic!("M3: missing kernel physical base for HHDM proof"));
    let hhdm_ptr = (boot.hhdm_offset + kernel_phys) as *const u8;
    // SAFETY: The new PML4 maps the kernel image's physical range into the
    // HHDM at this exact virtual address, and the byte is readable.
    let first_byte = unsafe { ptr::read_volatile(hhdm_ptr) };
    kinfo!(
        "M3: proof hhdm_read va={:#018x} pa={:#018x} byte={:#04x}",
        hhdm_ptr as u64,
        kernel_phys,
        first_byte
    );

    let frame = buddy
        .alloc(0)
        .expect("M3: proof frame allocation failed after CR3 switch");
    let pattern_ptr = (boot.hhdm_offset + frame) as *mut u8;
    // SAFETY: `frame` is a newly allocated 4 KiB buddy frame; the new PML4
    // maps it in the HHDM and this is the only reference used for the pattern.
    unsafe {
        for idx in 0..16 {
            ptr::write_volatile(pattern_ptr.add(idx), 0xa5);
        }
    }
    let mut ok = true;
    // SAFETY: Same owned, HHDM-mapped frame as the writes above; volatile
    // reads observe the bytes just written through the new page tables.
    unsafe {
        for idx in 0..16 {
            ok &= ptr::read_volatile(pattern_ptr.add(idx)) == 0xa5;
        }
    }
    assert!(ok, "M3: proof pattern mismatch at frame {frame:#018x}");
    kinfo!(
        "M3: proof frame={:#018x} pattern=0xa5 bytes=16 ok (frame leaked)",
        frame
    );
}

fn mmio_window_start(boot: &BootInfo<'_>) -> u64 {
    let mut ranges = [nucleo_mm::paging::PhysRange::new(0, 0); MAX_PLAN];
    let mut len = 0usize;
    for region in boot.memmap() {
        let mapped = matches!(
            region.kind,
            MemRegionKind::Usable
                | MemRegionKind::BootloaderReclaimable
                | MemRegionKind::ExecutableAndModules
        );
        if !mapped {
            continue;
        }
        let start = align_down(region.base, PAGE_SIZE);
        let end = region
            .base
            .checked_add(region.length)
            .and_then(|end| align_up(end, PAGE_SIZE))
            .unwrap_or_else(|| panic!("M3: MMIO window range overflow"));
        assert!(len < MAX_PLAN, "M3: MMIO HHDM range list overflow");
        ranges[len] = nucleo_mm::paging::PhysRange::new(start, end - start);
        len += 1;
    }
    nucleo_mm::paging::find_mmio_window(
        boot.hhdm_offset,
        &ranges[..len],
        nucleo_mm::paging::CANONICAL_UPPER_BASE,
    )
    .unwrap_or_else(|| panic!("M3: no free MMIO virtual window"))
}

/// Maps one MMIO physical range into the kernel MMIO window as UC, 4 KiB, NX.
///
/// The range is page-rounded outward. Returns a virtual pointer to `phys`.
/// Panics on overlap, PAT/configuration errors, or mapping failures.
pub fn map_mmio(phys: u64, len: usize) -> *mut u8 {
    assert!(len > 0, "M3: MMIO map length is zero");
    let start = align_down(phys, PAGE_SIZE);
    let end = phys
        .checked_add(len as u64)
        .and_then(|v| align_up(v, PAGE_SIZE))
        .unwrap_or_else(|| panic!("M3: MMIO range overflow for {phys:#018x}"));

    // SAFETY: Single BSP, no APs, interrupts are not racing this global state.
    let state = unsafe { &mut *STATE.0.get() };
    let buddy = state
        .buddy
        .as_mut()
        .unwrap_or_else(|| panic!("M3: MMIO map before paging state init"));
    let va = state.mmio_next;
    let next = va
        .checked_add(end - start)
        .unwrap_or_else(|| panic!("M3: MMIO VA overflow"));
    assert!(
        next <= nucleo_mm::paging::KERNEL_IMAGE_VIRT_BASE,
        "M3: MMIO VA window exhausted"
    );

    let mut access = TableCtx {
        hhdm: state.hhdm_offset,
        buddy,
        tables: 0,
    };
    let mut sink = HhdmSink {
        hhdm: state.hhdm_offset,
    };
    map_range(
        MapRequest {
            root_phys: state.root_phys,
            va,
            pa: start,
            len: end - start,
            flags: PageFlags {
                writable: true,
                user: false,
                write_through: state.uc.write_through,
                cache_disable: state.uc.cache_disable,
                pat: state.uc.pat,
                nx: true,
                huge: false,
            },
            policy: PageSizePolicy::Always4K,
        },
        &mut access,
        &mut sink,
    )
    .unwrap_or_else(|err| panic!("M3: MMIO map failed for {phys:#018x}+{len:#x}: {err:?}"));

    // SAFETY: `invlpg` invalidates one TLB entry for this CPU; the page was
    // just installed in the active kernel PML4 and no AP can hold a stale entry.
    unsafe {
        core::arch::asm!("invlpg [{}]", in(reg) va, options(nostack, preserves_flags));
    }
    state.mmio_next = next;
    (va + (phys - start)) as *mut u8
}

/// Builds the kernel-owned page tables and switches to them.
///
/// Stores the buddy allocator and MMIO mapping state globally (single-CPU).
pub fn setup_kernel_paging(boot: &BootInfo<'_>, mut buddy: BuddyAllocator<'static>) {
    let pat = cpu::read_pat();
    let uc = pat_bits_for(pat, PatMemoryType::Uncacheable)
        .unwrap_or_else(|| panic!("M3: IA32_PAT has no UC/UC- slot: {pat:#018x}"));
    let wb = pat_bits_for(pat, PatMemoryType::WriteBack)
        .unwrap_or_else(|| panic!("M3: IA32_PAT has no WB slot: {pat:#018x}"));
    kinfo!(
        "M3: PAT={:#018x} uc=(pwt={} pcd={} pat={}) wb=(pwt={} pcd={} pat={}) read-only",
        pat,
        uc.write_through as u8,
        uc.cache_disable as u8,
        uc.pat as u8,
        wb.write_through as u8,
        wb.cache_disable as u8,
        wb.pat as u8
    );

    if !cpu::supports_nx() {
        panic!("M3: CPU does not advertise NX support");
    }
    let nxe_changed = cpu::enable_efer_nxe();
    let wp_changed = cpu::enable_cr0_wp();
    kinfo!(
        "M3: EFER.NXE={} CR0.WP={} SMEP/SMAP=untouched",
        if nxe_changed {
            "enabled"
        } else {
            "already set"
        },
        if wp_changed { "enabled" } else { "already set" }
    );

    let plan = build_plan(boot, wb);
    let root = pml4_phys(boot);
    kinfo!(
        "M3: map plan regions={} root_phys={:#018x} policy=W^X",
        plan.len,
        root
    );
    for region in plan.as_slice() {
        kdebug!(
            "M3: map {} va=[{:#018x}..{:#018x}) pa=[{:#018x}..{:#018x}) len={} flags={} policy={:?}",
            region.label,
            region.va,
            region.va + region.len,
            region.pa,
            region.pa + region.len,
            region.len,
            flags_text(region.flags),
            region.policy
        );
    }

    let free_before = buddy.free_frames();
    let mut access = TableCtx {
        hhdm: boot.hhdm_offset,
        buddy: &mut buddy,
        tables: 0,
    };
    let mut sink = HhdmSink {
        hhdm: boot.hhdm_offset,
    };
    for region in plan.as_slice() {
        map_range(
            MapRequest {
                root_phys: root,
                va: region.va,
                pa: region.pa,
                len: region.len,
                flags: region.flags,
                policy: region.policy,
            },
            &mut access,
            &mut sink,
        )
        .unwrap_or_else(|err| {
            panic!(
                "M3: map failed for {} [{:#018x}..{:#018x}): {:?}",
                region.label,
                region.va,
                region.va + region.len,
                err
            )
        });
    }

    let tables = access.tables;
    let free_after = access.buddy.free_frames();
    if free_after + tables != free_before {
        panic!(
            "M3: map frame accounting failed: before={} after={} tables={}",
            free_before, free_after, tables
        );
    }
    kinfo!(
        "M3: map free_before_map={} free_after_map={} tables={}",
        free_before,
        free_after,
        tables
    );
    kinfo!("M3: map relation ok (free_after_map == free_before_map - tables)");
    kinfo!("M3: map no-free policy: page-table frames are intentionally leaked in M3");

    kinfo!("M3: map switching to kernel-owned CR3 phys={:#018x}", root);
    cpu::write_cr3(root);
    kinfo!("M3: CR3 switched; bootloader page tables no longer active");

    proof_of_life(boot, &mut buddy);

    let mmio_next = mmio_window_start(boot);
    // SAFETY: Single BSP, no APs, and this is the only initialization of the
    // paging state. The buddy allocator is moved into global storage so MMIO
    // mapping can allocate page-table frames after boot.
    unsafe {
        let state = &mut *STATE.0.get();
        state.hhdm_offset = boot.hhdm_offset;
        state.root_phys = root;
        state.uc = uc;
        state.mmio_next = mmio_next;
        state.buddy = Some(buddy);
    }
    kinfo!("M3: MMIO window start={:#018x}", mmio_next);
}

/// Runs `f` with mutable access to the global buddy allocator.
pub fn with_buddy<R>(f: impl FnOnce(&mut BuddyAllocator<'static>) -> R) -> R {
    // SAFETY: Single BSP, no APs, no concurrent MMIO mapping in M3.
    let state = unsafe { &mut *STATE.0.get() };
    let buddy = state
        .buddy
        .as_mut()
        .unwrap_or_else(|| panic!("M3: buddy not initialized"));
    f(buddy)
}
