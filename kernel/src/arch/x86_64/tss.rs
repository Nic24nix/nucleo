//! 64-bit Task State Segment (`TSS`) with dedicated IST stacks.
//!
//! IST1 handles `#DF` (Double Fault), IST2 handles `#NMI`, IST3 handles
//! `#MC` (Machine Check), and IST4 handles `#PF` (Page Fault). Fatal CPU
//! exceptions therefore never run on a corrupted kernel stack. Guard pages
//! under each IST stack are added in M2.

use core::cell::UnsafeCell;
use core::mem::size_of;

const IST_STACK_SIZE: usize = 16 * 1024;

#[repr(C, align(16))]
struct IstStack([u8; IST_STACK_SIZE]);

#[repr(C, packed(4))]
struct TaskStateSegment {
    reserved_1: u32,
    rsp: [u64; 3],
    reserved_2: u64,
    ist: [u64; 7],
    reserved_3: u64,
    reserved_4: u16,
    iomap_base: u16,
}

const _: () = assert!(size_of::<TaskStateSegment>() == 104);

impl TaskStateSegment {
    const fn new() -> Self {
        Self {
            reserved_1: 0,
            rsp: [0; 3],
            reserved_2: 0,
            ist: [0; 7],
            reserved_3: 0,
            reserved_4: 0,
            iomap_base: size_of::<TaskStateSegment>() as u16,
        }
    }
}

struct SyncCell<T>(UnsafeCell<T>);

// SAFETY: Accessed exclusively during single-CPU early initialization in M1.
// M3/M4 moves TSS ownership into `PerCpu`.
unsafe impl<T> Sync for SyncCell<T> {}

static TSS: SyncCell<TaskStateSegment> = SyncCell(UnsafeCell::new(TaskStateSegment::new()));
static IST1_DF_STACK: SyncCell<IstStack> = SyncCell(UnsafeCell::new(IstStack([0; IST_STACK_SIZE])));
static IST2_NMI_STACK: SyncCell<IstStack> =
    SyncCell(UnsafeCell::new(IstStack([0; IST_STACK_SIZE])));
static IST3_MC_STACK: SyncCell<IstStack> = SyncCell(UnsafeCell::new(IstStack([0; IST_STACK_SIZE])));
static IST4_PF_STACK: SyncCell<IstStack> = SyncCell(UnsafeCell::new(IstStack([0; IST_STACK_SIZE])));

/// Populates the BSP TSS with IST1 (`#DF`), IST2 (`#NMI`), IST3 (`#MC`), and
/// IST4 (`#PF`) stacks.
pub fn init() {
    // SAFETY: Single-CPU initialization before interrupts or SMP are enabled.
    // Stack pointers point to the top of 16-byte-aligned static buffers.
    unsafe {
        let tss = &mut *TSS.0.get();
        tss.ist[0] = (IST1_DF_STACK.0.get() as u64) + (IST_STACK_SIZE as u64);
        tss.ist[1] = (IST2_NMI_STACK.0.get() as u64) + (IST_STACK_SIZE as u64);
        tss.ist[2] = (IST3_MC_STACK.0.get() as u64) + (IST_STACK_SIZE as u64);
        tss.ist[3] = (IST4_PF_STACK.0.get() as u64) + (IST_STACK_SIZE as u64);
    }
}

/// Returns the virtual base address of the BSP TSS.
pub fn tss_addr() -> u64 {
    TSS.0.get() as u64
}

/// Returns the virtual range occupied by the BSP TSS.
pub fn tss_range() -> (u64, usize) {
    (
        core::ptr::addr_of!(TSS) as u64,
        size_of::<TaskStateSegment>(),
    )
}

/// Returns the virtual ranges of IST1..=IST4 stacks, in TSS slot order.
pub fn ist_ranges() -> [(u64, usize); 4] {
    [
        (core::ptr::addr_of!(IST1_DF_STACK) as u64, IST_STACK_SIZE),
        (core::ptr::addr_of!(IST2_NMI_STACK) as u64, IST_STACK_SIZE),
        (core::ptr::addr_of!(IST3_MC_STACK) as u64, IST_STACK_SIZE),
        (core::ptr::addr_of!(IST4_PF_STACK) as u64, IST_STACK_SIZE),
    ]
}

/// Returns the byte size of the hardware TSS descriptor limit (`size - 1`).
pub const fn tss_limit() -> u32 {
    (size_of::<TaskStateSegment>() - 1) as u32
}
