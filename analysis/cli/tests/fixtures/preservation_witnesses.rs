#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.word_constant_join,"ax",@progbits
.globl word_constant_join
.type word_constant_join,@function
word_constant_join:
lui t0,0x20107
beqz a0,2f
lw t1,0(t0)
ori t1,t1,1
j 3f
2:
lw t1,0(t0)
ori t1,t1,2
3:
sw t1,0(t0)
ret
.size word_constant_join,.-word_constant_join
.section .text.word_word_join,"ax",@progbits
.globl word_word_join
.type word_word_join,@function
word_word_join:
lui t0,0x20107
beqz a0,2f
lw t1,0(t0)
j 3f
2:
lw t1,4(t0)
3:
sw t1,0(t0)
ret
.size word_word_join,.-word_word_join
"#);
