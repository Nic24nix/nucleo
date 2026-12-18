OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

/* Higher-half kernel base (-2 GiB, compatible with -C code-model=kernel). */
KERNEL_VIRT_BASE = 0xffffffff80000000;

PHDRS
{
    limine_requests PT_LOAD FLAGS(6); /* R | W (NX) */
    text            PT_LOAD FLAGS(5); /* R | X      */
    rodata          PT_LOAD FLAGS(4); /* R          */
    data            PT_LOAD FLAGS(6); /* R | W (NX) */
}

SECTIONS
{
    . = KERNEL_VIRT_BASE;

    __kernel_start = .;

    .limine_requests : {
        KEEP(*(.limine_requests_start))
        KEEP(*(.limine_requests))
        KEEP(*(.limine_requests_end))
    } :limine_requests

    . = ALIGN(CONSTANT(MAXPAGESIZE));

    __text_start = .;
    .text : {
        *(.text .text.*)
    } :text
    __text_end = .;

    . = ALIGN(CONSTANT(MAXPAGESIZE));

    __rodata_start = .;
    .rodata : {
        *(.rodata .rodata.*)
    } :rodata
    __rodata_end = .;

    . = ALIGN(CONSTANT(MAXPAGESIZE));

    __data_start = .;
    .data : {
        *(.data .data.*)
    } :data
    __data_end = .;

    __bss_start = .;
    .bss : {
        *(.bss .bss.*)
        *(COMMON)
    } :data
    . = ALIGN(CONSTANT(MAXPAGESIZE));
    __bss_end = .;

    __kernel_end = .;

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note .note.*)
        *(.comment)
    }
}
