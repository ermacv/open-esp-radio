#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax

.section .text.finite_128_160_0_false_false,"ax",@progbits
.globl finite_128_160_0_false_false
.type finite_128_160_0_false_false,@function
finite_128_160_0_false_false:
    beqz a0, 2f
    li a3, 128
    j 3f
2:  li a3, 160
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_128_160_0_false_false, .-finite_128_160_0_false_false

.section .text.finite_128_160_0_true_false,"ax",@progbits
.globl finite_128_160_0_true_false
.type finite_128_160_0_true_false,@function
finite_128_160_0_true_false:
    beqz a0, 2f
    li a3, 128
    j 3f
2:  li a3, 160
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_128_160_0_true_false, .-finite_128_160_0_true_false

.section .text.finite_128_160_1_false_false,"ax",@progbits
.globl finite_128_160_1_false_false
.type finite_128_160_1_false_false,@function
finite_128_160_1_false_false:
    beqz a0, 2f
    li a3, 32768
    j 3f
2:  li a3, 40960
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_128_160_1_false_false, .-finite_128_160_1_false_false

.section .text.finite_128_160_1_true_false,"ax",@progbits
.globl finite_128_160_1_true_false
.type finite_128_160_1_true_false,@function
finite_128_160_1_true_false:
    beqz a0, 2f
    li a3, 32768
    j 3f
2:  li a3, 40960
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_128_160_1_true_false, .-finite_128_160_1_true_false

.section .text.finite_128_160_2_false_false,"ax",@progbits
.globl finite_128_160_2_false_false
.type finite_128_160_2_false_false,@function
finite_128_160_2_false_false:
    beqz a0, 2f
    li a3, 8388608
    j 3f
2:  li a3, 10485760
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_128_160_2_false_false, .-finite_128_160_2_false_false

.section .text.finite_128_160_2_true_false,"ax",@progbits
.globl finite_128_160_2_true_false
.type finite_128_160_2_true_false,@function
finite_128_160_2_true_false:
    beqz a0, 2f
    li a3, 8388608
    j 3f
2:  li a3, 10485760
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_128_160_2_true_false, .-finite_128_160_2_true_false

.section .text.finite_128_160_3_false_false,"ax",@progbits
.globl finite_128_160_3_false_false
.type finite_128_160_3_false_false,@function
finite_128_160_3_false_false:
    beqz a0, 2f
    li a3, -2147483648
    j 3f
2:  li a3, -1610612736
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_128_160_3_false_false, .-finite_128_160_3_false_false

.section .text.finite_128_160_3_false_true,"ax",@progbits
.globl finite_128_160_3_false_true
.type finite_128_160_3_false_true,@function
finite_128_160_3_false_true:
    beqz a0, 2f
    li a3, -2147483648
    j 3f
2:  li a3, -1610612736
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_128_160_3_false_true, .-finite_128_160_3_false_true

.section .text.finite_128_160_3_true_false,"ax",@progbits
.globl finite_128_160_3_true_false
.type finite_128_160_3_true_false,@function
finite_128_160_3_true_false:
    beqz a0, 2f
    li a3, -2147483648
    j 3f
2:  li a3, -1610612736
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_128_160_3_true_false, .-finite_128_160_3_true_false

.section .text.finite_128_160_3_true_true,"ax",@progbits
.globl finite_128_160_3_true_true
.type finite_128_160_3_true_true,@function
finite_128_160_3_true_true:
    beqz a0, 2f
    li a3, -2147483648
    j 3f
2:  li a3, -1610612736
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_128_160_3_true_true, .-finite_128_160_3_true_true

.section .text.finite_1_5_0_false_false,"ax",@progbits
.globl finite_1_5_0_false_false
.type finite_1_5_0_false_false,@function
finite_1_5_0_false_false:
    beqz a0, 2f
    li a3, 1
    j 3f
2:  li a3, 5
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_1_5_0_false_false, .-finite_1_5_0_false_false

.section .text.finite_1_5_0_true_false,"ax",@progbits
.globl finite_1_5_0_true_false
.type finite_1_5_0_true_false,@function
finite_1_5_0_true_false:
    beqz a0, 2f
    li a3, 1
    j 3f
2:  li a3, 5
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_1_5_0_true_false, .-finite_1_5_0_true_false

.section .text.finite_1_5_1_false_false,"ax",@progbits
.globl finite_1_5_1_false_false
.type finite_1_5_1_false_false,@function
finite_1_5_1_false_false:
    beqz a0, 2f
    li a3, 256
    j 3f
2:  li a3, 1280
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_1_5_1_false_false, .-finite_1_5_1_false_false

.section .text.finite_1_5_1_true_false,"ax",@progbits
.globl finite_1_5_1_true_false
.type finite_1_5_1_true_false,@function
finite_1_5_1_true_false:
    beqz a0, 2f
    li a3, 256
    j 3f
2:  li a3, 1280
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_1_5_1_true_false, .-finite_1_5_1_true_false

.section .text.finite_1_5_2_false_false,"ax",@progbits
.globl finite_1_5_2_false_false
.type finite_1_5_2_false_false,@function
finite_1_5_2_false_false:
    beqz a0, 2f
    li a3, 65536
    j 3f
2:  li a3, 327680
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_1_5_2_false_false, .-finite_1_5_2_false_false

.section .text.finite_1_5_2_true_false,"ax",@progbits
.globl finite_1_5_2_true_false
.type finite_1_5_2_true_false,@function
finite_1_5_2_true_false:
    beqz a0, 2f
    li a3, 65536
    j 3f
2:  li a3, 327680
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_1_5_2_true_false, .-finite_1_5_2_true_false

.section .text.finite_1_5_3_false_false,"ax",@progbits
.globl finite_1_5_3_false_false
.type finite_1_5_3_false_false,@function
finite_1_5_3_false_false:
    beqz a0, 2f
    li a3, 16777216
    j 3f
2:  li a3, 83886080
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_1_5_3_false_false, .-finite_1_5_3_false_false

.section .text.finite_1_5_3_false_true,"ax",@progbits
.globl finite_1_5_3_false_true
.type finite_1_5_3_false_true,@function
finite_1_5_3_false_true:
    beqz a0, 2f
    li a3, 16777216
    j 3f
2:  li a3, 83886080
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_1_5_3_false_true, .-finite_1_5_3_false_true

.section .text.finite_1_5_3_true_false,"ax",@progbits
.globl finite_1_5_3_true_false
.type finite_1_5_3_true_false,@function
finite_1_5_3_true_false:
    beqz a0, 2f
    li a3, 16777216
    j 3f
2:  li a3, 83886080
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_1_5_3_true_false, .-finite_1_5_3_true_false

.section .text.finite_1_5_3_true_true,"ax",@progbits
.globl finite_1_5_3_true_true
.type finite_1_5_3_true_true,@function
finite_1_5_3_true_true:
    beqz a0, 2f
    li a3, 16777216
    j 3f
2:  li a3, 83886080
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_1_5_3_true_true, .-finite_1_5_3_true_true

.section .text.finite_0_85_0_false_false,"ax",@progbits
.globl finite_0_85_0_false_false
.type finite_0_85_0_false_false,@function
finite_0_85_0_false_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 85
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_0_85_0_false_false, .-finite_0_85_0_false_false

.section .text.finite_0_85_0_true_false,"ax",@progbits
.globl finite_0_85_0_true_false
.type finite_0_85_0_true_false,@function
finite_0_85_0_true_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 85
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_0_85_0_true_false, .-finite_0_85_0_true_false

.section .text.finite_0_85_1_false_false,"ax",@progbits
.globl finite_0_85_1_false_false
.type finite_0_85_1_false_false,@function
finite_0_85_1_false_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 21760
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_0_85_1_false_false, .-finite_0_85_1_false_false

.section .text.finite_0_85_1_true_false,"ax",@progbits
.globl finite_0_85_1_true_false
.type finite_0_85_1_true_false,@function
finite_0_85_1_true_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 21760
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_0_85_1_true_false, .-finite_0_85_1_true_false

.section .text.finite_0_85_2_false_false,"ax",@progbits
.globl finite_0_85_2_false_false
.type finite_0_85_2_false_false,@function
finite_0_85_2_false_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 5570560
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_0_85_2_false_false, .-finite_0_85_2_false_false

.section .text.finite_0_85_2_true_false,"ax",@progbits
.globl finite_0_85_2_true_false
.type finite_0_85_2_true_false,@function
finite_0_85_2_true_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 5570560
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_0_85_2_true_false, .-finite_0_85_2_true_false

.section .text.finite_0_85_3_false_false,"ax",@progbits
.globl finite_0_85_3_false_false
.type finite_0_85_3_false_false,@function
finite_0_85_3_false_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 1426063360
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_0_85_3_false_false, .-finite_0_85_3_false_false

.section .text.finite_0_85_3_false_true,"ax",@progbits
.globl finite_0_85_3_false_true
.type finite_0_85_3_false_true,@function
finite_0_85_3_false_true:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 1426063360
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_0_85_3_false_true, .-finite_0_85_3_false_true

.section .text.finite_0_85_3_true_false,"ax",@progbits
.globl finite_0_85_3_true_false
.type finite_0_85_3_true_false,@function
finite_0_85_3_true_false:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 1426063360
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_0_85_3_true_false, .-finite_0_85_3_true_false

.section .text.finite_0_85_3_true_true,"ax",@progbits
.globl finite_0_85_3_true_true
.type finite_0_85_3_true_true,@function
finite_0_85_3_true_true:
    beqz a0, 2f
    li a3, 0
    j 3f
2:  li a3, 1426063360
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_0_85_3_true_true, .-finite_0_85_3_true_true

.section .text.finite_127_255_0_false_false,"ax",@progbits
.globl finite_127_255_0_false_false
.type finite_127_255_0_false_false,@function
finite_127_255_0_false_false:
    beqz a0, 2f
    li a3, 127
    j 3f
2:  li a3, 255
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_127_255_0_false_false, .-finite_127_255_0_false_false

.section .text.finite_127_255_0_true_false,"ax",@progbits
.globl finite_127_255_0_true_false
.type finite_127_255_0_true_false,@function
finite_127_255_0_true_false:
    beqz a0, 2f
    li a3, 127
    j 3f
2:  li a3, 255
3:  lui a5, 0x20107
    lw a4, 0(a5)
    andi a4, a4, -256
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_127_255_0_true_false, .-finite_127_255_0_true_false

.section .text.finite_127_255_1_false_false,"ax",@progbits
.globl finite_127_255_1_false_false
.type finite_127_255_1_false_false,@function
finite_127_255_1_false_false:
    beqz a0, 2f
    li a3, 32512
    j 3f
2:  li a3, 65280
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_127_255_1_false_false, .-finite_127_255_1_false_false

.section .text.finite_127_255_1_true_false,"ax",@progbits
.globl finite_127_255_1_true_false
.type finite_127_255_1_true_false,@function
finite_127_255_1_true_false:
    beqz a0, 2f
    li a3, 32512
    j 3f
2:  li a3, 65280
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -65281
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_127_255_1_true_false, .-finite_127_255_1_true_false

.section .text.finite_127_255_2_false_false,"ax",@progbits
.globl finite_127_255_2_false_false
.type finite_127_255_2_false_false,@function
finite_127_255_2_false_false:
    beqz a0, 2f
    li a3, 8323072
    j 3f
2:  li a3, 16711680
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_127_255_2_false_false, .-finite_127_255_2_false_false

.section .text.finite_127_255_2_true_false,"ax",@progbits
.globl finite_127_255_2_true_false
.type finite_127_255_2_true_false,@function
finite_127_255_2_true_false:
    beqz a0, 2f
    li a3, 8323072
    j 3f
2:  li a3, 16711680
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, -16711681
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_127_255_2_true_false, .-finite_127_255_2_true_false

.section .text.finite_127_255_3_false_false,"ax",@progbits
.globl finite_127_255_3_false_false
.type finite_127_255_3_false_false,@function
finite_127_255_3_false_false:
    beqz a0, 2f
    li a3, 2130706432
    j 3f
2:  li a3, -16777216
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_127_255_3_false_false, .-finite_127_255_3_false_false

.section .text.finite_127_255_3_false_true,"ax",@progbits
.globl finite_127_255_3_false_true
.type finite_127_255_3_false_true,@function
finite_127_255_3_false_true:
    beqz a0, 2f
    li a3, 2130706432
    j 3f
2:  li a3, -16777216
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a4, a3
    sw a4, 0(a5)
    ret
.size finite_127_255_3_false_true, .-finite_127_255_3_false_true

.section .text.finite_127_255_3_true_false,"ax",@progbits
.globl finite_127_255_3_true_false
.type finite_127_255_3_true_false,@function
finite_127_255_3_true_false:
    beqz a0, 2f
    li a3, 2130706432
    j 3f
2:  li a3, -16777216
3:  lui a5, 0x20107
    lw a4, 0(a5)
    li t1, 16777215
and a4, a4, t1
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_127_255_3_true_false, .-finite_127_255_3_true_false

.section .text.finite_127_255_3_true_true,"ax",@progbits
.globl finite_127_255_3_true_true
.type finite_127_255_3_true_true,@function
finite_127_255_3_true_true:
    beqz a0, 2f
    li a3, 2130706432
    j 3f
2:  li a3, -16777216
3:  lui a5, 0x20107
    lw a4, 0(a5)
    slli a4, a4, 8
srli a4, a4, 8
    or a4, a3, a4
    sw a4, 0(a5)
    ret
.size finite_127_255_3_true_true, .-finite_127_255_3_true_true
"#);
