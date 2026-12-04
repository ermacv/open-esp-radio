#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.section .text.unresolved,"ax",@progbits
.globl unresolved
.type unresolved,@function
unresolved:
sw a0,0(a1)
ret
.size unresolved,.-unresolved
.section .text.selected,"ax",@progbits
.globl selected
.type selected,@function
selected:
lui t0,0x20107
sw a0,0(t0)
ret
.size selected,.-selected
.section .text.indexed,"ax",@progbits
.globl indexed
.type indexed,@function
indexed:
andi a1,a1,3
slli a1,a1,2
lui t0,0x20107
add t0,t0,a1
sw a0,0(t0)
ret
.size indexed,.-indexed
.section .text.alternatives,"ax",@progbits
.globl alternatives
.type alternatives,@function
alternatives:
lui t0,0x20107
beqz a0,2f
addi t0,t0,4
2:
lw t1,0(t0)
ori t1,t1,1
sw t1,0(t0)
ret
.size alternatives,.-alternatives

"#);
