#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.limited,"ax",@progbits
.globl limited
.type limited,@function
limited:
addi sp,sp,-512
sw ra,508(sp)
call external
sw a0, 0(sp)
call external
sw a0, 4(sp)
call external
sw a0, 8(sp)
call external
sw a0, 12(sp)
call external
sw a0, 16(sp)
call external
sw a0, 20(sp)
call external
sw a0, 24(sp)
call external
sw a0, 28(sp)
call external
sw a0, 32(sp)
call external
sw a0, 36(sp)
call external
sw a0, 40(sp)
call external
sw a0, 44(sp)
call external
sw a0, 48(sp)
call external
sw a0, 52(sp)
call external
sw a0, 56(sp)
call external
sw a0, 60(sp)
call external
sw a0, 64(sp)
call external
sw a0, 68(sp)
call external
sw a0, 72(sp)
call external
sw a0, 76(sp)
call external
sw a0, 80(sp)
call external
sw a0, 84(sp)
call external
sw a0, 88(sp)
call external
sw a0, 92(sp)
call external
sw a0, 96(sp)
call external
sw a0, 100(sp)
call external
sw a0, 104(sp)
call external
sw a0, 108(sp)
call external
sw a0, 112(sp)
call external
sw a0, 116(sp)
call external
sw a0, 120(sp)
call external
sw a0, 124(sp)
call external
sw a0, 128(sp)
call external
sw a0, 132(sp)
call external
sw a0, 136(sp)
call external
sw a0, 140(sp)
call external
sw a0, 144(sp)
call external
sw a0, 148(sp)
call external
sw a0, 152(sp)
call external
sw a0, 156(sp)
call external
sw a0, 160(sp)
call external
sw a0, 164(sp)
call external
sw a0, 168(sp)
call external
sw a0, 172(sp)
call external
sw a0, 176(sp)
call external
sw a0, 180(sp)
call external
sw a0, 184(sp)
call external
sw a0, 188(sp)
call external
sw a0, 192(sp)
call external
sw a0, 196(sp)
call external
sw a0, 200(sp)
call external
sw a0, 204(sp)
call external
sw a0, 208(sp)
call external
sw a0, 212(sp)
call external
sw a0, 216(sp)
call external
sw a0, 220(sp)
call external
sw a0, 224(sp)
call external
sw a0, 228(sp)
call external
sw a0, 232(sp)
call external
sw a0, 236(sp)
call external
sw a0, 240(sp)
call external
sw a0, 244(sp)
call external
sw a0, 248(sp)
call external
sw a0, 252(sp)
call external
sw a0, 256(sp)
call external
sw a0, 260(sp)
call external
sw a0, 264(sp)
call external
sw a0, 268(sp)
call external
sw a0, 272(sp)
call external
sw a0, 276(sp)
call external
sw a0, 280(sp)
call external
sw a0, 284(sp)
call external
sw a0, 288(sp)
call external
sw a0, 292(sp)
call external
sw a0, 296(sp)
call external
sw a0, 300(sp)
call external
sw a0, 304(sp)
call external
sw a0, 308(sp)
call external
sw a0, 312(sp)
call external
sw a0, 316(sp)
call external
sw a0, 320(sp)
call external
sw a0, 324(sp)
call external
sw a0, 328(sp)
call external
sw a0, 332(sp)
call external
sw a0, 336(sp)
call external
sw a0, 340(sp)
call external
sw a0, 344(sp)
call external
sw a0, 348(sp)
call external
sw a0, 352(sp)
call external
sw a0, 356(sp)
call external
sw a0, 360(sp)
call external
sw a0, 364(sp)
call external
sw a0, 368(sp)
call external
sw a0, 372(sp)
call external
sw a0, 376(sp)
call external
sw a0, 380(sp)
call external
sw a0, 384(sp)
call external
sw a0, 388(sp)
call external
sw a0, 392(sp)
call external
sw a0, 396(sp)

lui t0,0x20107
lw a0,0(t0)
call identity
lw ra,508(sp)
addi sp,sp,512
ret
.size limited,.-limited
.section .text.healthy,"ax",@progbits
.globl healthy
.type healthy,@function
healthy:
lui t0,0x20107
lw a0,4(t0)
ret
.size healthy,.-healthy
.section .text.identity,"ax",@progbits
.globl identity
.type identity,@function
identity: ret
.size identity,.-identity
"#);
