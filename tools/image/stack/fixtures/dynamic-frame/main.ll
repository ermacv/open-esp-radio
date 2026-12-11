
target datalayout = "e-m:e-p:32:32-i64:64-n32-S128"
target triple = "riscv32-unknown-none-elf"

define void @dynamic(i32 %n) {
  %buffer = alloca i8, i32 %n, align 4
  call void @sink(ptr %buffer)
  ret void
}

define void @sink(ptr %p) noinline {
  ret void
}
