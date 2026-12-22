#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.caller,"ax",@progbits
.globl caller
.type caller,@function
caller:
call external
addi t0, a0, 1
ret
.size caller, .-caller
"#);
