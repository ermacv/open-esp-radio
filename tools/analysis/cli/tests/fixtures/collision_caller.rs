#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.collision,"ax",@progbits
.globl collision
.type collision,@function
collision:
bnez a0, 1f
1: li a0, 37
li a1, 0
ret
.size collision, .-collision
.section .text.collision_root,"ax",@progbits
.globl collision_root
.type collision_root,@function
collision_root:
addi sp, sp, -16
sw ra, 12(sp)
call collision
lw ra, 12(sp)
addi sp, sp, 16
ret
.size collision_root, .-collision_root
"#);
