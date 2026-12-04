#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.joined,"ax",@progbits
.globl joined
.type joined,@function
joined:
lui a5,0x20107
lw t0,0(a5)
beqz a0,2f
andi t1,t0,-2
j 3f
2: andi t1,t0,-2
3: sw t1,0(a5)
ret
.size joined,.-joined
.section .text.stacked,"ax",@progbits
.globl stacked
.type stacked,@function
stacked:
lui a5,0x20107
addi sp,sp,-16
lw t0,0(a5)
sw t0,0(sp)
lw t1,0(sp)
sw t1,0(a5)
addi sp,sp,16
ret
.size stacked,.-stacked
.section .text.argument,"ax",@progbits
.globl argument
.type argument,@function
argument:
lui a5,0x20107
sw a0,0(a5)
ret
.size argument,.-argument
.section .text.returned,"ax",@progbits
.globl returned
.type returned,@function
returned:
lui a5,0x20107
mv s1,ra
lw a0,0(a5)
call identity
lui a5,0x20107
sw a0,0(a5)
mv ra,s1
ret
.size returned,.-returned
.section .text.inverted,"ax",@progbits
.globl inverted
.type inverted,@function
inverted:
lui a5,0x20107
lw t0,0(a5)
xori t0,t0,-1
sw t0,0(a5)
ret
.size inverted,.-inverted
.section .text.ram,"ax",@progbits
.globl ram
.type ram,@function
ram:
lui a5,0x20107
lui t0,0x40800
lw t1,0(t0)
sw t1,0(a5)
ret
.size ram,.-ram
.section .text.identity,"ax",@progbits
.globl identity
.type identity,@function
identity:
ret
.size identity,.-identity
"#);
