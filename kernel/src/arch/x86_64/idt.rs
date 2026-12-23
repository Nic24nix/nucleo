//! Interrupt Descriptor Table (`IDT`) and CPU exception/interrupt handlers.

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::mem::size_of;
use core::sync::atomic::{AtomicU64, Ordering};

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

// SAFETY: Accessed exclusively during single-CPU early initialization.
unsafe impl<T> Sync for SyncCell<T> {}

static IDT: SyncCell<IdtTable> = SyncCell(UnsafeCell::new(IdtTable(
    [IdtEntry::missing(); IDT_ENTRIES],
)));

/// Saved CPU register state passed to interrupt/exception dispatch.
#[repr(C)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

pub const TIMER_TICK_VECTOR: u8 = 0x30;
pub const TEST_SELF_IPI_VECTOR: u8 = 0x40;
pub const SPURIOUS_VECTOR: u8 = 0xFF;

static SPURIOUS_COUNT: AtomicU64 = AtomicU64::new(0);
static SELF_IPI_COUNT: AtomicU64 = AtomicU64::new(0);
static TICK_COUNT: AtomicU64 = AtomicU64::new(0);
/// [first tick rdtsc, last tick rdtsc] — minimal atomic timestamp array.
static TICK_TSCS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

pub fn spurious_count() -> u64 {
    SPURIOUS_COUNT.load(Ordering::Relaxed)
}

pub fn self_ipi_count() -> u64 {
    SELF_IPI_COUNT.load(Ordering::Relaxed)
}

pub fn tick_count() -> u64 {
    TICK_COUNT.load(Ordering::Relaxed)
}

/// Delta between the first and last tick `rdtsc` values.
pub fn tick_tsc_delta() -> u64 {
    TICK_TSCS[1]
        .load(Ordering::Relaxed)
        .saturating_sub(TICK_TSCS[0].load(Ordering::Relaxed))
}

extern "C" {
    static isr_stub_table: [u64; 32];
    static irq_stub_table: [u64; 224];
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
    ".macro IRQ_NOERR vec",
    ".align 16",
    "irq_stub_\\vec:",
    "    push 0",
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
    "IRQ_NOERR 32",
    "IRQ_NOERR 33",
    "IRQ_NOERR 34",
    "IRQ_NOERR 35",
    "IRQ_NOERR 36",
    "IRQ_NOERR 37",
    "IRQ_NOERR 38",
    "IRQ_NOERR 39",
    "IRQ_NOERR 40",
    "IRQ_NOERR 41",
    "IRQ_NOERR 42",
    "IRQ_NOERR 43",
    "IRQ_NOERR 44",
    "IRQ_NOERR 45",
    "IRQ_NOERR 46",
    "IRQ_NOERR 47",
    "IRQ_NOERR 48",
    "IRQ_NOERR 49",
    "IRQ_NOERR 50",
    "IRQ_NOERR 51",
    "IRQ_NOERR 52",
    "IRQ_NOERR 53",
    "IRQ_NOERR 54",
    "IRQ_NOERR 55",
    "IRQ_NOERR 56",
    "IRQ_NOERR 57",
    "IRQ_NOERR 58",
    "IRQ_NOERR 59",
    "IRQ_NOERR 60",
    "IRQ_NOERR 61",
    "IRQ_NOERR 62",
    "IRQ_NOERR 63",
    "IRQ_NOERR 64",
    "IRQ_NOERR 65",
    "IRQ_NOERR 66",
    "IRQ_NOERR 67",
    "IRQ_NOERR 68",
    "IRQ_NOERR 69",
    "IRQ_NOERR 70",
    "IRQ_NOERR 71",
    "IRQ_NOERR 72",
    "IRQ_NOERR 73",
    "IRQ_NOERR 74",
    "IRQ_NOERR 75",
    "IRQ_NOERR 76",
    "IRQ_NOERR 77",
    "IRQ_NOERR 78",
    "IRQ_NOERR 79",
    "IRQ_NOERR 80",
    "IRQ_NOERR 81",
    "IRQ_NOERR 82",
    "IRQ_NOERR 83",
    "IRQ_NOERR 84",
    "IRQ_NOERR 85",
    "IRQ_NOERR 86",
    "IRQ_NOERR 87",
    "IRQ_NOERR 88",
    "IRQ_NOERR 89",
    "IRQ_NOERR 90",
    "IRQ_NOERR 91",
    "IRQ_NOERR 92",
    "IRQ_NOERR 93",
    "IRQ_NOERR 94",
    "IRQ_NOERR 95",
    "IRQ_NOERR 96",
    "IRQ_NOERR 97",
    "IRQ_NOERR 98",
    "IRQ_NOERR 99",
    "IRQ_NOERR 100",
    "IRQ_NOERR 101",
    "IRQ_NOERR 102",
    "IRQ_NOERR 103",
    "IRQ_NOERR 104",
    "IRQ_NOERR 105",
    "IRQ_NOERR 106",
    "IRQ_NOERR 107",
    "IRQ_NOERR 108",
    "IRQ_NOERR 109",
    "IRQ_NOERR 110",
    "IRQ_NOERR 111",
    "IRQ_NOERR 112",
    "IRQ_NOERR 113",
    "IRQ_NOERR 114",
    "IRQ_NOERR 115",
    "IRQ_NOERR 116",
    "IRQ_NOERR 117",
    "IRQ_NOERR 118",
    "IRQ_NOERR 119",
    "IRQ_NOERR 120",
    "IRQ_NOERR 121",
    "IRQ_NOERR 122",
    "IRQ_NOERR 123",
    "IRQ_NOERR 124",
    "IRQ_NOERR 125",
    "IRQ_NOERR 126",
    "IRQ_NOERR 127",
    "IRQ_NOERR 128",
    "IRQ_NOERR 129",
    "IRQ_NOERR 130",
    "IRQ_NOERR 131",
    "IRQ_NOERR 132",
    "IRQ_NOERR 133",
    "IRQ_NOERR 134",
    "IRQ_NOERR 135",
    "IRQ_NOERR 136",
    "IRQ_NOERR 137",
    "IRQ_NOERR 138",
    "IRQ_NOERR 139",
    "IRQ_NOERR 140",
    "IRQ_NOERR 141",
    "IRQ_NOERR 142",
    "IRQ_NOERR 143",
    "IRQ_NOERR 144",
    "IRQ_NOERR 145",
    "IRQ_NOERR 146",
    "IRQ_NOERR 147",
    "IRQ_NOERR 148",
    "IRQ_NOERR 149",
    "IRQ_NOERR 150",
    "IRQ_NOERR 151",
    "IRQ_NOERR 152",
    "IRQ_NOERR 153",
    "IRQ_NOERR 154",
    "IRQ_NOERR 155",
    "IRQ_NOERR 156",
    "IRQ_NOERR 157",
    "IRQ_NOERR 158",
    "IRQ_NOERR 159",
    "IRQ_NOERR 160",
    "IRQ_NOERR 161",
    "IRQ_NOERR 162",
    "IRQ_NOERR 163",
    "IRQ_NOERR 164",
    "IRQ_NOERR 165",
    "IRQ_NOERR 166",
    "IRQ_NOERR 167",
    "IRQ_NOERR 168",
    "IRQ_NOERR 169",
    "IRQ_NOERR 170",
    "IRQ_NOERR 171",
    "IRQ_NOERR 172",
    "IRQ_NOERR 173",
    "IRQ_NOERR 174",
    "IRQ_NOERR 175",
    "IRQ_NOERR 176",
    "IRQ_NOERR 177",
    "IRQ_NOERR 178",
    "IRQ_NOERR 179",
    "IRQ_NOERR 180",
    "IRQ_NOERR 181",
    "IRQ_NOERR 182",
    "IRQ_NOERR 183",
    "IRQ_NOERR 184",
    "IRQ_NOERR 185",
    "IRQ_NOERR 186",
    "IRQ_NOERR 187",
    "IRQ_NOERR 188",
    "IRQ_NOERR 189",
    "IRQ_NOERR 190",
    "IRQ_NOERR 191",
    "IRQ_NOERR 192",
    "IRQ_NOERR 193",
    "IRQ_NOERR 194",
    "IRQ_NOERR 195",
    "IRQ_NOERR 196",
    "IRQ_NOERR 197",
    "IRQ_NOERR 198",
    "IRQ_NOERR 199",
    "IRQ_NOERR 200",
    "IRQ_NOERR 201",
    "IRQ_NOERR 202",
    "IRQ_NOERR 203",
    "IRQ_NOERR 204",
    "IRQ_NOERR 205",
    "IRQ_NOERR 206",
    "IRQ_NOERR 207",
    "IRQ_NOERR 208",
    "IRQ_NOERR 209",
    "IRQ_NOERR 210",
    "IRQ_NOERR 211",
    "IRQ_NOERR 212",
    "IRQ_NOERR 213",
    "IRQ_NOERR 214",
    "IRQ_NOERR 215",
    "IRQ_NOERR 216",
    "IRQ_NOERR 217",
    "IRQ_NOERR 218",
    "IRQ_NOERR 219",
    "IRQ_NOERR 220",
    "IRQ_NOERR 221",
    "IRQ_NOERR 222",
    "IRQ_NOERR 223",
    "IRQ_NOERR 224",
    "IRQ_NOERR 225",
    "IRQ_NOERR 226",
    "IRQ_NOERR 227",
    "IRQ_NOERR 228",
    "IRQ_NOERR 229",
    "IRQ_NOERR 230",
    "IRQ_NOERR 231",
    "IRQ_NOERR 232",
    "IRQ_NOERR 233",
    "IRQ_NOERR 234",
    "IRQ_NOERR 235",
    "IRQ_NOERR 236",
    "IRQ_NOERR 237",
    "IRQ_NOERR 238",
    "IRQ_NOERR 239",
    "IRQ_NOERR 240",
    "IRQ_NOERR 241",
    "IRQ_NOERR 242",
    "IRQ_NOERR 243",
    "IRQ_NOERR 244",
    "IRQ_NOERR 245",
    "IRQ_NOERR 246",
    "IRQ_NOERR 247",
    "IRQ_NOERR 248",
    "IRQ_NOERR 249",
    "IRQ_NOERR 250",
    "IRQ_NOERR 251",
    "IRQ_NOERR 252",
    "IRQ_NOERR 253",
    "IRQ_NOERR 254",
    "IRQ_NOERR 255",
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
    ".global irq_stub_table",
    "irq_stub_table:",
    "    .quad irq_stub_32, irq_stub_33, irq_stub_34, irq_stub_35, irq_stub_36, irq_stub_37, irq_stub_38, irq_stub_39",
    "    .quad irq_stub_40, irq_stub_41, irq_stub_42, irq_stub_43, irq_stub_44, irq_stub_45, irq_stub_46, irq_stub_47",
    "    .quad irq_stub_48, irq_stub_49, irq_stub_50, irq_stub_51, irq_stub_52, irq_stub_53, irq_stub_54, irq_stub_55",
    "    .quad irq_stub_56, irq_stub_57, irq_stub_58, irq_stub_59, irq_stub_60, irq_stub_61, irq_stub_62, irq_stub_63",
    "    .quad irq_stub_64, irq_stub_65, irq_stub_66, irq_stub_67, irq_stub_68, irq_stub_69, irq_stub_70, irq_stub_71",
    "    .quad irq_stub_72, irq_stub_73, irq_stub_74, irq_stub_75, irq_stub_76, irq_stub_77, irq_stub_78, irq_stub_79",
    "    .quad irq_stub_80, irq_stub_81, irq_stub_82, irq_stub_83, irq_stub_84, irq_stub_85, irq_stub_86, irq_stub_87",
    "    .quad irq_stub_88, irq_stub_89, irq_stub_90, irq_stub_91, irq_stub_92, irq_stub_93, irq_stub_94, irq_stub_95",
    "    .quad irq_stub_96, irq_stub_97, irq_stub_98, irq_stub_99, irq_stub_100, irq_stub_101, irq_stub_102, irq_stub_103",
    "    .quad irq_stub_104, irq_stub_105, irq_stub_106, irq_stub_107, irq_stub_108, irq_stub_109, irq_stub_110, irq_stub_111",
    "    .quad irq_stub_112, irq_stub_113, irq_stub_114, irq_stub_115, irq_stub_116, irq_stub_117, irq_stub_118, irq_stub_119",
    "    .quad irq_stub_120, irq_stub_121, irq_stub_122, irq_stub_123, irq_stub_124, irq_stub_125, irq_stub_126, irq_stub_127",
    "    .quad irq_stub_128, irq_stub_129, irq_stub_130, irq_stub_131, irq_stub_132, irq_stub_133, irq_stub_134, irq_stub_135",
    "    .quad irq_stub_136, irq_stub_137, irq_stub_138, irq_stub_139, irq_stub_140, irq_stub_141, irq_stub_142, irq_stub_143",
    "    .quad irq_stub_144, irq_stub_145, irq_stub_146, irq_stub_147, irq_stub_148, irq_stub_149, irq_stub_150, irq_stub_151",
    "    .quad irq_stub_152, irq_stub_153, irq_stub_154, irq_stub_155, irq_stub_156, irq_stub_157, irq_stub_158, irq_stub_159",
    "    .quad irq_stub_160, irq_stub_161, irq_stub_162, irq_stub_163, irq_stub_164, irq_stub_165, irq_stub_166, irq_stub_167",
    "    .quad irq_stub_168, irq_stub_169, irq_stub_170, irq_stub_171, irq_stub_172, irq_stub_173, irq_stub_174, irq_stub_175",
    "    .quad irq_stub_176, irq_stub_177, irq_stub_178, irq_stub_179, irq_stub_180, irq_stub_181, irq_stub_182, irq_stub_183",
    "    .quad irq_stub_184, irq_stub_185, irq_stub_186, irq_stub_187, irq_stub_188, irq_stub_189, irq_stub_190, irq_stub_191",
    "    .quad irq_stub_192, irq_stub_193, irq_stub_194, irq_stub_195, irq_stub_196, irq_stub_197, irq_stub_198, irq_stub_199",
    "    .quad irq_stub_200, irq_stub_201, irq_stub_202, irq_stub_203, irq_stub_204, irq_stub_205, irq_stub_206, irq_stub_207",
    "    .quad irq_stub_208, irq_stub_209, irq_stub_210, irq_stub_211, irq_stub_212, irq_stub_213, irq_stub_214, irq_stub_215",
    "    .quad irq_stub_216, irq_stub_217, irq_stub_218, irq_stub_219, irq_stub_220, irq_stub_221, irq_stub_222, irq_stub_223",
    "    .quad irq_stub_224, irq_stub_225, irq_stub_226, irq_stub_227, irq_stub_228, irq_stub_229, irq_stub_230, irq_stub_231",
    "    .quad irq_stub_232, irq_stub_233, irq_stub_234, irq_stub_235, irq_stub_236, irq_stub_237, irq_stub_238, irq_stub_239",
    "    .quad irq_stub_240, irq_stub_241, irq_stub_242, irq_stub_243, irq_stub_244, irq_stub_245, irq_stub_246, irq_stub_247",
    "    .quad irq_stub_248, irq_stub_249, irq_stub_250, irq_stub_251, irq_stub_252, irq_stub_253, irq_stub_254, irq_stub_255",
    ".popsection",
    dispatch = sym interrupt_dispatch,
);

/// Installs CPU exception/interrupt handlers and executes `lidt`.
pub fn init() {
    // SAFETY: Single-CPU early init; stub tables contain valid entry points
    // generated above, IDT is static, and TSS ISTs point to dedicated stacks.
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
        for (i, handler) in irq_stub_table.iter().enumerate() {
            idt.0[32 + i].set_handler(*handler, 0);
        }

        let idtr = DescriptorTablePointer {
            limit: (size_of::<IdtTable>() - 1) as u16,
            base: idt as *const IdtTable as u64,
        };
        asm!("lidt [{idtr}]", idtr = in(reg) &idtr, options(readonly, nostack, preserves_flags));
    }
}

pub fn range() -> (u64, usize) {
    (core::ptr::addr_of!(IDT) as u64, size_of::<IdtTable>())
}

extern "C" fn interrupt_dispatch(frame: &InterruptFrame) {
    let vector = frame.vector as u8;
    if frame.vector < 32 {
        exception_dispatch(frame);
        return;
    }

    // Spurious LAPIC vector: no EOI.
    if vector == SPURIOUS_VECTOR {
        SPURIOUS_COUNT.fetch_add(1, Ordering::Relaxed);
        return;
    }

    if vector == TEST_SELF_IPI_VECTOR {
        SELF_IPI_COUNT.fetch_add(1, Ordering::Relaxed);
    }

    // Periodic LAPIC tick handler: minimal work only — atomic counter, rdtsc
    // into the last position of a small atomic array, and EOI below.
    if vector == TIMER_TICK_VECTOR {
        let n = TICK_COUNT.fetch_add(1, Ordering::Relaxed);
        let now = super::cpu::rdtsc();
        if n == 0 {
            TICK_TSCS[0].store(now, Ordering::Relaxed);
        }
        TICK_TSCS[1].store(now, Ordering::Relaxed);
    }

    // SAFETY: Called from interrupt context for a LAPIC-delivered vector.
    // EOI is only sent for non-spurious vectors.
    unsafe {
        super::lapic::eoi_current();
    }
}

extern "C" fn exception_dispatch(frame: &InterruptFrame) {
    let name = exception_name(frame.vector);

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
        _ => "Reserved/Unknown",
    }
}
