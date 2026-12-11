#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.caller,"ax",@progbits
.globl caller
.type caller,@function
caller:
call external
addi sp,sp,-16
sw a0,0(sp)
lw t0,0(s0)
sw t0,0(sp)
lw t1,0(sp)
addi sp,sp,16
bnez t1,1f
1: ret
.size caller, .-caller
"#);
