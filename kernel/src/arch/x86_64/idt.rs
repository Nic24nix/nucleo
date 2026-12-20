//! Interrupt Descriptor Table (`IDT`) and CPU exception handlers (M1).

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::mem::size_of;

use super::gdt::KERNEL_CODE_SEL;
use crate::{kerror, kinfo};

const IDT_ENTRIES: usize = 256;
const GATE_INTERRUPT: u8 = 0x8E; // Present=1, DPL=0, Type=0xE (64-bit interrupt gate)

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

const _: () = assert!(size_of::<IdtEntry>() == 16);

impl IdtEntry {
    const fn missing() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            reserved: 0,
        }
    }

    fn set_handler(&mut self, handler: u64, ist_index: u8) {
        self.offset_low = handler as u16;
        self.selector = KERNEL_CODE_SEL;
        self.ist = ist_index & 0x7;
        self.type_attr = GATE_INTERRUPT;
        self.offset_mid = (handler >> 16) as u16;
        self.offset_high = (handler >> 32) as u32;
        self.reserved = 0;
    }
}

#[repr(C, align(16))]
struct IdtTable([IdtEntry; IDT_ENTRIES]);

#[repr(C, packed)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

struct SyncCell<T>(UnsafeCell<T>);

// SAFETY: Accessed exclusively during single-CPU early initialization in M1.
unsafe impl<T> Sync for SyncCell<T> {}

static IDT: SyncCell<IdtTable> = SyncCell(UnsafeCell::new(IdtTable(
    [IdtEntry::missing(); IDT_ENTRIES],
)));

/// Saved CPU register state passed to `exception_dispatch`.
#[repr(C)]
pub struct InterruptFrame {
    /// General-purpose registers saved by `idt_common_stub`.
    pub r15: u64,
    /// Saved `r14`.
    pub r14: u64,
    /// Saved `r13`.
    pub r13: u64,
    /// Saved `r12`.
    pub r12: u64,
    /// Saved `r11`.
    pub r11: u64,
    /// Saved `r10`.
    pub r10: u64,
    /// Saved `r9`.
    pub r9: u64,
    /// Saved `r8`.
    pub r8: u64,
    /// Saved `rbp`.
    pub rbp: u64,
    /// Saved `rdi`.
    pub rdi: u64,
    /// Saved `rsi`.
    pub rsi: u64,
    /// Saved `rdx`.
    pub rdx: u64,
    /// Saved `rcx`.
    pub rcx: u64,
    /// Saved `rbx`.
    pub rbx: u64,
    /// Saved `rax`.
    pub rax: u64,
    /// Exception vector number (`0..=31`).
    pub vector: u64,
    /// Hardware error code (or `0` for vectors without one).
    pub error_code: u64,
    /// Faulting/return instruction pointer pushed by CPU.
    pub rip: u64,
    /// Code segment selector pushed by CPU.
    pub cs: u64,
    /// `RFLAGS` pushed by CPU.
    pub rflags: u64,
    /// Stack pointer pushed by CPU.
    pub rsp: u64,
    /// Stack segment selector pushed by CPU.
    pub ss: u64,
}

extern "C" {
    static isr_stub_table: [u64; 32];
}

global_asm!(
    ".macro ISR_NOERR vec",
    ".align 16",
    "isr_stub_\\vec:",
    "    push 0",
    "    push \\vec",
    "    jmp idt_common_stub",
    ".endm",
    "",
    ".macro ISR_ERR vec",
    ".align 16",
    "isr_stub_\\vec:",
    "    push \\vec",
    "    jmp idt_common_stub",
    ".endm",
    "",
    "ISR_NOERR 0",
    "ISR_NOERR 1",
    "ISR_NOERR 2",
    "ISR_NOERR 3",
    "ISR_NOERR 4",
    "ISR_NOERR 5",
    "ISR_NOERR 6",
    "ISR_NOERR 7",
    "ISR_ERR   8",
    "ISR_NOERR 9",
    "ISR_ERR   10",
    "ISR_ERR   11",
    "ISR_ERR   12",
    "ISR_ERR   13",
    "ISR_ERR   14",
    "ISR_NOERR 15",
    "ISR_NOERR 16",
    "ISR_ERR   17",
    "ISR_NOERR 18",
    "ISR_NOERR 19",
    "ISR_NOERR 20",
    "ISR_ERR   21",
    "ISR_NOERR 22",
    "ISR_NOERR 23",
    "ISR_NOERR 24",
    "ISR_NOERR 25",
    "ISR_NOERR 26",
    "ISR_NOERR 27",
    "ISR_NOERR 28",
    "ISR_ERR   29",
    "ISR_ERR   30",
    "ISR_NOERR 31",
    "",
    ".align 16",
    "idt_common_stub:",
    "    push rax",
    "    push rbx",
    "    push rcx",
    "    push rdx",
    "    push rsi",
    "    push rdi",
    "    push rbp",
    "    push r8",
    "    push r9",
    "    push r10",
    "    push r11",
    "    push r12",
    "    push r13",
    "    push r14",
    "    push r15",
    "    mov rdi, rsp",
    "    mov rbx, rsp",
    "    and rsp, -16",
    "    call {dispatch}",
    "    mov rsp, rbx",
    "    pop r15",
    "    pop r14",
    "    pop r13",
    "    pop r12",
    "    pop r11",
    "    pop r10",
    "    pop r9",
    "    pop r8",
    "    pop rbp",
    "    pop rdi",
    "    pop rsi",
    "    pop rdx",
    "    pop rcx",
    "    pop rbx",
    "    pop rax",
    "    add rsp, 16",
    "    iretq",
    "",
    ".pushsection .rodata",
    ".align 8",
    ".global isr_stub_table",
    "isr_stub_table:",
    "    .quad isr_stub_0,  isr_stub_1,  isr_stub_2,  isr_stub_3",
    "    .quad isr_stub_4,  isr_stub_5,  isr_stub_6,  isr_stub_7",
    "    .quad isr_stub_8,  isr_stub_9,  isr_stub_10, isr_stub_11",
    "    .quad isr_stub_12, isr_stub_13, isr_stub_14, isr_stub_15",
    "    .quad isr_stub_16, isr_stub_17, isr_stub_18, isr_stub_19",
    "    .quad isr_stub_20, isr_stub_21, isr_stub_22, isr_stub_23",
    "    .quad isr_stub_24, isr_stub_25, isr_stub_26, isr_stub_27",
    "    .quad isr_stub_28, isr_stub_29, isr_stub_30, isr_stub_31",
    ".popsection",
    dispatch = sym exception_dispatch,
);

/// Installs CPU exception handlers (vectors `0..=31`) and executes `lidt`.
///
/// `#DF` uses IST1 and `#PF` uses IST4, both with dedicated stacks in the TSS.
pub fn init() {
    // SAFETY: Single-CPU early init; `isr_stub_table` contains 32 valid entry
    // points generated by `global_asm!` above, `IDT` is `'static`, and TSS
    // IST1/IST4 point to dedicated stacks. This runs before any `mov cr3`.
    unsafe {
        let idt = &mut *IDT.0.get();
        for vec in 0..32 {
            let ist = match vec {
                2 => 2,  // NMI -> IST2
                8 => 1,  // Double Fault -> IST1
                14 => 4, // Page Fault -> IST4
                18 => 3, // Machine Check -> IST3
                _ => 0,
            };
            idt.0[vec].set_handler(isr_stub_table[vec], ist);
        }

        let idtr = DescriptorTablePointer {
            limit: (size_of::<IdtTable>() - 1) as u16,
            base: idt as *const IdtTable as u64,
        };

        asm!("lidt [{idtr}]", idtr = in(reg) &idtr, options(readonly, nostack, preserves_flags));
    }
}

/// Returns the virtual range occupied by the IDT.
pub fn range() -> (u64, usize) {
    (core::ptr::addr_of!(IDT) as u64, size_of::<IdtTable>())
}

extern "C" fn exception_dispatch(frame: &InterruptFrame) {
    let name = exception_name(frame.vector);

    // Vector 3 (`#BP` / `int3`) is recoverable so the M1 self-test can return cleanly.
    if frame.vector == 3 {
        kinfo!(
            "Caught recoverable exception #{} ({}) at rip={:#018x}",
            frame.vector,
            name,
            frame.rip
        );
        return;
    }

    kerror!("========================================");
    kerror!("CPU EXCEPTION #{}: {}", frame.vector, name);
    kerror!(
        "  err={:#018x} rip={:#018x} cs={:#06x} rflags={:#018x}",
        frame.error_code,
        frame.rip,
        frame.cs,
        frame.rflags
    );
    kerror!("  rsp={:#018x} ss={:#06x}", frame.rsp, frame.ss);
    if frame.vector == 14 {
        kerror!(
            "  #PF cr2={:#018x} rip={:#018x} err={:#018x}",
            super::cpu::read_cr2(),
            frame.rip,
            frame.error_code
        );
    }
    kerror!(
        "  rax={:#018x} rbx={:#018x} rcx={:#018x} rdx={:#018x}",
        frame.rax,
        frame.rbx,
        frame.rcx,
        frame.rdx
    );
    kerror!(
        "  rsi={:#018x} rdi={:#018x} rbp={:#018x}",
        frame.rsi,
        frame.rdi,
        frame.rbp
    );
    kerror!(
        "  r8 ={:#018x} r9 ={:#018x} r10={:#018x} r11={:#018x}",
        frame.r8,
        frame.r9,
        frame.r10,
        frame.r11
    );
    kerror!(
        "  r12={:#018x} r13={:#018x} r14={:#018x} r15={:#018x}",
        frame.r12,
        frame.r13,
        frame.r14,
        frame.r15
    );
    kerror!("========================================");
    super::cpu::halt_loop();
}

fn exception_name(vector: u64) -> &'static str {
    match vector {
        0 => "Divide Error (#DE)",
        1 => "Debug (#DB)",
        2 => "Non-Maskable Interrupt (NMI)",
        3 => "Breakpoint (#BP)",
        4 => "Overflow (#OF)",
        5 => "Bound Range Exceeded (#BR)",
        6 => "Invalid Opcode (#UD)",
        7 => "Device Not Available (#NM)",
        8 => "Double Fault (#DF)",
        9 => "Coprocessor Segment Overrun",
        10 => "Invalid TSS (#TS)",
        11 => "Segment Not Present (#NP)",
        12 => "Stack-Segment Fault (#SS)",
        13 => "General Protection Fault (#GP)",
        14 => "Page Fault (#PF)",
        16 => "x87 Floating-Point Exception (#MF)",
        17 => "Alignment Check (#AC)",
        18 => "Machine Check (#MC)",
        19 => "SIMD Floating-Point Exception (#XM)",
        20 => "Virtualization Exception (#VE)",
        21 => "Control Protection Exception (#CP)",
        29 => "VMM Communication Exception (#VC)",
        30 => "Security Exception (#SX)",
        _ => "Reserved Exception",
    }
}
