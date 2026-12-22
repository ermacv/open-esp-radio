#![no_std]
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
function caller
lui t0, 0x20107
lw a2, 0(t0)
call rom_body
ret
end caller
function partial_caller
call rom_partial
bnez a0, 1f
1: ret
end partial_caller
function recursive_caller
call rom_recursive
bnez a0, 1f
1: ret
end recursive_caller
"#);
