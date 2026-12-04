#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.leaf,"ax",@progbits
.globl leaf
.type leaf,@function
leaf:
li a0, 37
li a1, 0
ret
.size leaf, .-leaf
.section .text.middle,"ax",@progbits
.globl middle
.type middle,@function
middle:
addi sp, sp, -16
sw ra, 12(sp)
call leaf
lw ra, 12(sp)
addi sp, sp, 16
ret
.size middle, .-middle
.section .text.root,"ax",@progbits
.globl root
.type root,@function
root:
addi sp, sp, -16
sw ra, 12(sp)
call middle
lw ra, 12(sp)
addi sp, sp, 16
ret
.size root, .-root
.section .text.tail_constant,"ax",@progbits
.globl tail_constant
.type tail_constant,@function
tail_constant:
tail leaf
.size tail_constant, .-tail_constant
.section .text.tail_root,"ax",@progbits
.globl tail_root
.type tail_root,@function
tail_root:
addi sp, sp, -16
sw ra, 12(sp)
call tail_constant
lw ra, 12(sp)
addi sp, sp, 16
ret
.size tail_root, .-tail_root
.section .text.opaque_constant,"ax",@progbits
.globl opaque_constant
.type opaque_constant,@function
opaque_constant:
addi sp, sp, -16
sw ra, 12(sp)
call external
li a0, 41
li a1, 0
lw ra, 12(sp)
addi sp, sp, 16
ret
.size opaque_constant, .-opaque_constant
.section .text.opaque_root,"ax",@progbits
.globl opaque_root
.type opaque_root,@function
opaque_root:
addi sp, sp, -16
sw ra, 12(sp)
call opaque_constant
lw ra, 12(sp)
addi sp, sp, 16
ret
.size opaque_root, .-opaque_root
.section .text.unsupported_constant,"ax",@progbits
.globl unsupported_constant
.type unsupported_constant,@function
unsupported_constant:
ecall
li a0, 43
li a1, 0
ret
.size unsupported_constant, .-unsupported_constant
.section .text.unsupported_root,"ax",@progbits
.globl unsupported_root
.type unsupported_root,@function
unsupported_root:
addi sp, sp, -16
sw ra, 12(sp)
call unsupported_constant
lw ra, 12(sp)
addi sp, sp, 16
ret
.size unsupported_root, .-unsupported_root
.section .text.limited,"ax",@progbits
.globl limited
.type limited,@function
limited:
li t0, 0
beq a2, t0, .Lcase0
li t0, 1
beq a2, t0, .Lcase1
li t0, 2
beq a2, t0, .Lcase2
li t0, 3
beq a2, t0, .Lcase3
li t0, 4
beq a2, t0, .Lcase4
li t0, 5
beq a2, t0, .Lcase5
li t0, 6
beq a2, t0, .Lcase6
li t0, 7
beq a2, t0, .Lcase7
li a0, 8
j .Ljoin
.Lcase0:
li a0, 0
j .Ljoin
.Lcase1:
li a0, 1
j .Ljoin
.Lcase2:
li a0, 2
j .Ljoin
.Lcase3:
li a0, 3
j .Ljoin
.Lcase4:
li a0, 4
j .Ljoin
.Lcase5:
li a0, 5
j .Ljoin
.Lcase6:
li a0, 6
j .Ljoin
.Lcase7:
li a0, 7
j .Ljoin
.Ljoin:
li a1, 0
ret
.size limited, .-limited
.section .text.limited_root,"ax",@progbits
.globl limited_root
.type limited_root,@function
limited_root:
addi sp, sp, -16
sw ra, 12(sp)
call limited
lw ra, 12(sp)
addi sp, sp, 16
ret
.size limited_root, .-limited_root
"#);
