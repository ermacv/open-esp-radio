#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.caller,"ax",@progbits
.globl caller
.type caller,@function
caller:
bnez a2, 1f
1: call opaque
ret
.size caller, .-caller
"#);
