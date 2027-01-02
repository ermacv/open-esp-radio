//! What the root spends of the program's rights on the platform: the places and the cells
//! of this package that it fills once.
//!
//! The first right is the chip's own, by which the PAC gives its partitions. The
//! second is the interrupt table's ([`TableRight`]), whose tokens the program's start
//! takes. Behind [`ClockCounter`] the series is the root's.

use oer_portable_memory_placement::Next;
use oer_soc_espressif_family_interrupt_table::TableRight;

/// The place of the harts' pending and enable bytes.
pub type PendingBytes = Next<TableRight>;
/// The core-control words, for the cores' owner and the fatal paths.
pub type CoreControl = Next<PendingBytes>;
/// UART0's clock word, for the fatal paths.
pub type Uart0Clock = Next<CoreControl>;
/// Each hart's debug status.
pub type DebugStatus = Next<Uart0Clock>;
/// Every hart's pending sources.
pub type PendingSources = Next<DebugStatus>;

/// Every hart's enable bytes, by which the entry of a line without a row closes it.
pub type UnservedLines = Next<PendingSources>;

/// Hart 0's software line, for who wakes its executor.
pub type Cpu0Line = Next<UnservedLines>;
/// Hart 1's.
pub type Cpu1Line = Next<Cpu0Line>;
/// The system timer's counter, for every clock.
pub type ClockCounter = Next<Cpu1Line>;
