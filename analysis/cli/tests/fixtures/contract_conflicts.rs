#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.first_bad,"ax",@progbits
.globl first_bad
.type first_bad,@function
first_bad: beq a0, a1, 1f
1: ret
.size first_bad, .-first_bad
.section .text.second_bad,"ax",@progbits
.globl second_bad
.type second_bad,@function
second_bad: lui t0, 0x20107
sw a2, 0(t0)
ret
.size second_bad, .-second_bad
.section .text.last_good,"ax",@progbits
.globl last_good
.type last_good,@function
last_good: lui t0, 0x20107
lw t1, 0(t0)
ret
.size last_good, .-last_good
"#);
