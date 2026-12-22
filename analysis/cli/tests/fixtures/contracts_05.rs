#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.caller,"ax",@progbits
.globl caller
.type caller,@function
caller:
lui t0, 0x20107
lw a4, 0(t0)
call external
ret
.size caller, .-caller
"#);
