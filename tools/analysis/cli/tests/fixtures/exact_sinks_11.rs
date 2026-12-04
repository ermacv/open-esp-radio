#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.shaped,"ax",@progbits
.globl shaped
.type shaped,@function
shaped: call opaque
ret
.size shaped, .-shaped
.section .text.root,"ax",@progbits
.globl root
.type root,@function
root: lui t0, 0x20107
lw a1, 0(t0)
call shaped
ret
.size root, .-root
"#);
