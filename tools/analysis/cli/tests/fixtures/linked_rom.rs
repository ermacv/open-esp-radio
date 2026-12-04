#![no_std]
#![no_main]
#[panic_handler] fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }
core::arch::global_asm!(r#"
.option norvc
.option norelax
.macro function name
.section .text.\name,"ax",@progbits
.globl \name
.type \name,@function
\name:
.endm
.macro end name
.size \name, .-\name
.endm
function rom_body
bnez a2, 1f
1: li a0, 37
li a1, 5
ret
end rom_body
function rom_may
add t0, a2, a3
bnez t0, 1f
1: li a0, 0
li a1, 0
ret
end rom_may
function rom_partial
jr a2
end rom_partial
function rom_recursive
call rom_recursive
ret
end rom_recursive
function rom_return
lui t0, 0x20107
lw a0, 0(t0)
ret
end rom_return
"#);
