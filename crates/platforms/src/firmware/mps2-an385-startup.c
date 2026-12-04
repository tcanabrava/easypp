/* Default Cortex-M3 startup for easypp's MPS2 AN385 profile. */
extern unsigned char __stack_top, __data_load, __data_start, __data_end;
extern unsigned char __bss_start, __bss_end;

typedef void (*handler)(void);
extern handler __preinit_array_start[], __preinit_array_end[];
extern handler __init_array_start[], __init_array_end[];

extern int main(void);
void Reset_Handler(void);
static void default_handler(void);
void SysTick_Handler(void) __attribute__((weak, alias("default_handler")));

__attribute__((section(".isr_vector"), used))
const handler vectors[48] = {
    [0] = (handler)&__stack_top,
    [1] = Reset_Handler,
    [2] = default_handler,
    [3] = default_handler,
    [4] = default_handler,
    [5] = default_handler,
    [6] = default_handler,
    [11] = default_handler,
    [12] = default_handler,
    [14] = default_handler,
    [15] = SysTick_Handler,
    [16 ... 47] = default_handler,
};

static void default_handler(void)
{
    for (;;)
        __asm__ volatile("wfi");
}

void Reset_Handler(void)
{
    const unsigned char *source = &__data_load;
    for (volatile unsigned char *p = &__data_start; p < &__data_end; ++p)
        *p = *source++;
    for (volatile unsigned char *p = &__bss_start; p < &__bss_end; ++p)
        *p = 0;

    for (handler *f = __preinit_array_start; f < __preinit_array_end; ++f)
        (*f)();
    for (handler *f = __init_array_start; f < __init_array_end; ++f)
        (*f)();

    (void)main();
    default_handler();
}
