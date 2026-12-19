ENTRY(_start)
SECTIONS {
    . = 0x200000;
    .boot_header : {
        LONG(0x34364b53) /* SK64 */
        LONG(_start)
        LONG(__bss_start)
        LONG(__bss_end)
    }
    .text : { *(.text._start) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) }
    .data : { *(.data .data.*) *(.got .got.*) }
    .bss (NOLOAD) : ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(16);
        . += 64K; /* Kernel stack */
        __bss_end = .;
    }
    /DISCARD/ : { *(.eh_frame .eh_frame_hdr) }
}
