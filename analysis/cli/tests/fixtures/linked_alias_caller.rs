#![no_std]
core::arch::global_asm!(r#"
.option norvc
.option norelax
.globl rom_alias
.set rom_alias, 1073741824
.section .text.alias_caller,"ax",@progbits
.globl alias_caller
.type alias_caller,@function
alias_caller:
call rom_alias
bnez a0, 1f
1: ret
.size alias_caller, .-alias_caller
"#);
