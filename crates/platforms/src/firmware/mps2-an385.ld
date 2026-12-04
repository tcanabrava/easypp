ENTRY(Reset_Handler)
ASSERT(DEFINED(Reset_Handler), "Startup must define Reset_Handler")

MEMORY {
    ROM (rx)  : ORIGIN = 0x00000000, LENGTH = 4M
    RAM (rwx) : ORIGIN = 0x20000000, LENGTH = 128K
}

__stack_top = ORIGIN(RAM) + LENGTH(RAM);

PHDRS {
    rom PT_LOAD FLAGS(5);
    data PT_LOAD FLAGS(6);
}

SECTIONS {
    .vectors : {
        KEEP(*(.isr_vector .vectors))
    } > ROM :rom
    ASSERT(SIZEOF(.vectors) >= 8, "Startup must supply a vector table")

    .text : {
        *(.text .text.*)
        *(.rodata .rodata.*)
    } > ROM :rom

    .preinit_array : {
        __preinit_array_start = .;
        KEEP(*(.preinit_array))
        __preinit_array_end = .;
    } > ROM :rom
    .init_array : {
        __init_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*)))
        KEEP(*(.init_array))
        __init_array_end = .;
    } > ROM :rom

    .data : {
        __data_start = .;
        *(.data .data.*)
        __data_end = .;
    } > RAM AT> ROM :data
    __data_load = LOADADDR(.data);

    .bss (NOLOAD) : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    } > RAM :data

    /DISCARD/ : { *(.ARM.exidx* .ARM.extab*) }
}
