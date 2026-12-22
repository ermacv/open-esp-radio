#![no_std]

core::arch::global_asm!(r#"
.attribute arch, "rv32i2p1_m2p0_a2p1_c2p0_zicsr2p0"
.option norvc
.option norelax
.macro function name
.section .text.\name,"ax",@progbits
.globl \name
.type \name,@function
\name:
.endm
.macro end name
.size \name, .-\name
.endm

function unused_read
    lui t0, 0x20107
    lw t1, 0(t0)
    ret
end unused_read

function branch_read
    lui t0, 0x20107
    lw t1, 0(t0)
    bnez t1, 2f
    li a0, 0
    ret
2:  li a0, 1
    ret
end branch_read

function preserve_rmw
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, -2
    ori t1, t1, 1
    sw t1, 0(t0)
    ret
end preserve_rmw

function reset_write
    lui t0, 0x20107
    sw zero, 0(t0)
    ret
end reset_write

function nonreset_write
    lui t0, 0x20107
    li t1, 1
    sw t1, 0(t0)
    ret
end nonreset_write

function shifted_branch
    lui t0, 0x20107
    lw t1, 0(t0)
    srli t1, t1, 4
    andi t1, t1, 1
    bnez t1, 2f
    ret
2:  ret
end shifted_branch

function arithmetic_branch
    lui t0, 0x20107
    lw t1, 0(t0)
    add t1, t1, a0
    bnez t1, 2f
    ret
2:  ret
end arithmetic_branch

function load_address
    lui t0, 0x20107
    lw t1, 0(t0)
    lw t2, 0(t1)
    ret
end load_address

function call_argument
    lui t0, 0x20107
    lw a0, 0(t0)
    call external
    ret
end call_argument

function call_named_argument
    lui t0, 0x20107
    lw a0, 0(t0)
    call named_callee
    ret
end call_named_argument

function call_local_jal_argument
    lui t0, 0x20107
    lw a0, 0(t0)
    .insn 4, 0x008000ef // jal ra, +8 without a relocation
    ret
end call_local_jal_argument
.globl local_jal_callee
.type local_jal_callee,@function
local_jal_callee:
    bnez a0, 2f
2:  ret
.size local_jal_callee, .-local_jal_callee

function tail_named_argument
    lui t0, 0x20107
    lw a0, 0(t0)
    tail named_callee
end tail_named_argument

function call_indirect_argument
    lui t0, 0x20107
    lw a0, 0(t0)
    jalr ra, a1, 0
    ret
end call_indirect_argument

.globl rom_print
.set rom_print, 0x40012340
function call_rom_argument
    lui t0, 0x20107
    lw a0, 0(t0)
    lui t1, 0x40012
    addi t1, t1, 0x340
    jalr ra, t1, 0
    ret
end call_rom_argument

function named_callee
    bnez a0, 2f
2:  ret
end named_callee

function return_value
    lui t0, 0x20107
    lw a0, 0(t0)
    ret
end return_value

function store_other
    lui t0, 0x20107
    lw t1, 0(t0)
    sw t1, 4(t0)
    ret
end store_other

function moved_bit
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, 1
    slli t1, t1, 1
    sw t1, 0(t0)
    ret
end moved_bit

function inverted_bit
    lui t0, 0x20107
    lw t1, 0(t0)
    xori t1, t1, 1
    sw t1, 0(t0)
    ret
end inverted_bit

function partial_function
    lui t0, 0x20107
    lw t1, 0(t0)
    jr a2
end partial_function

function stack_spill
    lui t0, 0x20107
    lw t1, 0(t0)
    sw t1, -4(sp)
    ret
end stack_spill

function indirect_target
    lui t0, 0x20107
    lw t1, 0(t0)
    jr t1
end indirect_target

function unsupported_operation
    lui t0, 0x20107
    lw t1, 0(t0)
    ecall
    ret
end unsupported_operation

function signed_byte
    lui t0, 0x20107
    lb a0, 0(t0)
    ret
end signed_byte

function repeated_loads
    lui t0, 0x20107
    lw t1, 0(t0)
    lw t2, 0(t0)
    bnez t2, 2f
    ret
2:  ret
end repeated_loads

function used_and_spilled
    lui t0, 0x20107
    lw a0, 0(t0)
    sw a0, -4(sp)
    ret
end used_and_spilled

function variable_and
    lui t0, 0x20107
    lw t1, 0(t0)
    and t1, t1, a0
    andi t1, t1, 1
    bnez t1, 2f
    ret
2:  ret
end variable_and

function lost_join
    lui t0, 0x20107
    lw t1, 0(t0)
    beqz a2, 2f
    mv t1, a3
2:  bnez t1, 3f
    ret
3:  ret
end lost_join

function loop_accumulate
    lui t0, 0x20107
    lw t1, 0(t0)
    li t2, 0
2:  add t2, t2, t1
    addi a2, a2, -1
    bnez a2, 2b
    bnez t2, 3f
    ret
3:  ret
end loop_accumulate

function stack_roundtrip
    addi sp, sp, -16
    lui t0, 0x20107
    lw t1, 0(t0)
    sw t1, 4(sp)
    lw t2, 4(sp)
    addi sp, sp, 16
    bnez t2, 2f
    ret
2:  ret
end stack_roundtrip

function saved_across_call
    lui t0, 0x20107
    lw s0, 0(t0)
    call external
    bnez s0, 2f
    ret
2:  ret
end saved_across_call

function isolated_opaque
    lui t0, 0x20107
    lw t1, 0(t0)
    lw t2, 4(t0)
    csrrw zero, 0x340, t1
    li t2, 0
    ret
end isolated_opaque

function dead_before_open_edge
    lui t0, 0x20107
    lw t1, 0(t0)
    li t1, 0
    jr a2
end dead_before_open_edge

function unknown_stack_byte
    lui t0, 0x20107
    lw t1, 0(t0)
    sub sp, sp, a2
    sb t1, 0(sp)
    li t1, 0
    ret
end unknown_stack_byte

function conflicting_join
    lui t0, 0x20107
    lw t1, 0(t0)
    beqz a2, 2f
    srli t1, t1, 4
    j 3f
2:  srli t1, t1, 8
3:  andi t1, t1, 1
    bnez t1, 4f
    ret
4:  ret
end conflicting_join

function dispatch_index
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, 3
    slli t1, t1, 2
    lui t2, %hi(read_table)
    addi t2, t2, %lo(read_table)
    add t1, t1, t2
    lw t1, 0(t1)
    jr t1
2:  ret
3:  ret
4:  ret
5:  ret
end dispatch_index
.section .rodata.read_table,"a",@progbits
.p2align 2
.type read_table,@object
read_table:
    .word 2b, 3b, 4b, 5b
.size read_table, .-read_table

function rmw_variable
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, -993
    slli t2, a0, 5
    andi t2, t2, 0x3e0
    or t1, t1, t2
    sw t1, 0(t0)
    ret
end rmw_variable

function rmw_clear
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, -993
    sw t1, 0(t0)
    ret
end rmw_clear

function rmw_constant
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, -993
    ori t1, t1, 0x140
    sw t1, 0(t0)
    ret
end rmw_constant

function rmw_set
    lui t0, 0x20107
    lw t1, 0(t0)
    ori t1, t1, 32
    sw t1, 0(t0)
    ret
end rmw_set

function rmw_sparse
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, -928
    slli t2, a0, 2
    andi t2, t2, 0x39f
    or t1, t1, t2
    sw t1, 0(t0)
    ret
end rmw_sparse

function rmw_join
    lui t0, 0x20107
    lw t1, 0(t0)
    beqz a0, 2f
    li t2, 1
    j 3f
2:  li t2, 0
3:  or t1, t1, t2
    sw t1, 0(t0)
    ret
end rmw_join

function rmw_xor
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t2, a0, 0
    ori t2, t2, 1
    xor t1, t1, t2
    sw t1, 0(t0)
    ret
end rmw_xor

function rmw_right_shift
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, -32
    srli t2, a0, 27
    or t1, t1, t2
    sw t1, 0(t0)
    ret
end rmw_right_shift

function rmw_variable_spilled
    addi sp, sp, -16
    lui t0, 0x20107
    lw t1, 0(t0)
    andi t1, t1, -993
    slli t2, a0, 5
    andi t2, t2, 0x3e0
    sw t2, 0(sp)
    lw t2, 0(sp)
    or t1, t1, t2
    sw t1, 0(t0)
    addi sp, sp, 16
    ret
end rmw_variable_spilled

function rmw_two_loads
    lui t0, 0x20107
    lw t1, 0(t0)
    lw t2, 0(t0)
    slli t1, t1, 18
    srli t1, t1, 4
    li t3, 0xf0003fff
    and t2, t2, t3
    or t2, t2, t1
    sw t2, 0(t0)
    ret
end rmw_two_loads
"#);
