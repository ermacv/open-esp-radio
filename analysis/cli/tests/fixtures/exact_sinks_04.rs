#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.caller,"ax",@progbits
.globl caller
.type caller,@function
caller:
call external
li a0, 0
bnez a0, 1f
1: ret
.size caller, .-caller
"#);
