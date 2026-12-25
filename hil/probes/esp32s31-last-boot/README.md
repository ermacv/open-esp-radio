# last-boot

A program that ends as the host asks, once in each way that the next start is told of
([the service](../../services/last-boot/src/lib.rs)): it restarts and the start after it
refuses, it traps on an illegal instruction, it traps a second time inside the handler of
the first, it traps inside an interrupt's handler, it starves its watchdog, it ends by a fault of its own, it restarts the chip, it
loads from a page that nothing maps, in the flash's window or in the PSRAM's. It says it is
well when the host asks that. How the last start ended, and how many came in a row, answers
the base module of the HIL agent (`base/boot`).

It also takes its console off USB and puts it back, at once or over a restart, and says how it
found it.

A second future has the owner of the cores: by it a program restarts the chip or ends by a
fault, and nothing else in the image can.

[The scenario](../../scenarios/last-boot/README.md) has the order and the verdict.
