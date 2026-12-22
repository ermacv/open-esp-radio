#![no_std]
core::arch::global_asm!(".section .text.external,\"ax\",@progbits\n.globl external\n.type external,@function\nexternal: bnez a0, 2f\n2: ret\n.size external, .-external");
