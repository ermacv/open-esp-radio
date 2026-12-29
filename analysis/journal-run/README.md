# Journal run

`oer-analysis-journal-run` runs a function of a linked image on the
evaluator, its device accesses on a journal over the caller's device models
(`oer-portable-machine-model`), and compares two journals in two planes. It is
a library of the analyzer: it names no vendor and no chip. What is run,
against what, on which models and from which files is its caller's
(`cargo vendor-run`, [`tools/vendor/run`](../../tools/vendor/run/README.md)).

## The path

| Hop | Module |
| --- | --- |
| An image laid out as the evaluator's memory, by sections: code, constants, its RAM (each `.data` section's bytes, the rest zero) by the toolchain's families and the RAM families the caller gives, and a 64 KiB stack below its RAM, all within the RAM the caller gives; an archive linked over it laid out the same way beside it; segments the caller gives (a table an argument points to) beside both, sharing no address | `image` |
| An archive linked over a base image by the pinned toolchain's `rust-lld` with a script written from the base image's symbol table: its global names at their addresses (an outside name binds to a global, never to a file's static), where both define one the archive's but for the names a script of the base image assigns (`link::assigned`, each checked to lead to the image's global of that name, or, for a name the image lacks, to be exactly the address of one of its data objects: the vendor renames a pointer in his scripts), the names the caller gives that neither defines at the addresses it gives, the archive's sections from the base the caller gives, with the input families the caller gives beside the toolchain's, comments, unwind tables and the GNU property note discarded; a global given two addresses, or one a script cannot hold, refuses the link, and so does any section the script does not place | `link` |
| The function run: `ra` a sentinel, `sp` the stack's top, `s0`–`s11` and `fs0`–`fs11` given named values and checked after the return; `frm` at `rne`, and no instruction that writes it; the arguments the caller gives in their registers; every other register unset | `run`, over `oer-analysis-riscv-execute`, `Runs::base().with(M).with(C).with(F)` |
| The bus: an address a journal memory holds is its access (`JournalLog::block_at`); a half-word is refused; a load the machine names a repeat of one that changed nothing, of the word the last read recorded, moves the time one microsecond and is answered by the models without being recorded (`JournalLog::sample_at`): the samples are counted and their count marked once, before the next entry or at the run's end, with which recorded read the wait begins at (`Begins`), and the last sample recorded behind it (`JournalLog::record_sample`); a call to the address the caller names is taken as a hold of `a0` microseconds; a call to an address the caller answers returns that answer in `a0`, or what the caller computes of its registers (`Answered`), unmarked; a call of the function the caller marks, its link a return into that function and not the one last marked, is marked with its target (`Mark::Called`), and a transfer back into the function ends it: the callee's own jumps and calls are not marked; a call of a function the caller names a pair's (`Calls::paired`) is marked `Mark::PairedBegan`, and its return `Mark::PairedEnded`, which ask nothing of time and are no access: such a call may lie inside another; the archive's weak functions the run called are told (`Run::weak`): another link may run another definition | `run` |
| Entries in one machine (`run_after`): a first, the caller's entries between in order, and a second, each from the memory the one before left, on one journal; an entry between that does not return stands for the second, which does not run | `run` |
| The two planes of a record, two views compared | `planes` |
| The two planes printed, each side under its caller's label | `report` |

## The two planes

The record stays whole. A view (`planes::view`) gives each entry a plane:

| Plane | Holds | Compared |
| --- | --- | --- |
| Accesses | every write; every read that is not a sample of a wait | exactly: order and values, to the first access where they part |
| Time | a hold (n µs), a timer's wait (n µs) and a wait for a device (its word, its bound or none, how it ended) | at each place, the number of accesses before it (`planes::time_by_place`): a hold and a timer's wait by their length, a wait by its word and how it ended and by its bound where both sides state one (`planes::Place::same`). Which place of one side is which of the other past the first parting is the caller's, which knows how the records align (`oer-tools-vendor-run` puts them by its blocks); `report::access_plane` prints the access plane alone |

- A wait's first read is an access; each read after it is a sample, counted
  and printed, never compared.
- A procedure run natively is lent the journal's time, whose entries say what
  was asked: a hold and a timer's wait are themselves, and a bounded poll with
  the mark of its end (`Mark::Polled`, its counter's) is a wait. One whose end
  nothing told is shown as that. A poll bounded by its samples, each a read of one word with one hold behind
  it, is a wait too, without a bound: what it holds between its samples is not compared, as the pace of
  the machine's loop is not.
- A run on the machine: a read followed by the count of its samples and the last of them is a
  wait without a bound, with the read before it where the loop's first turn left a register
  otherwise than it found it; a read found ready at once shows no wait; a taken
  call is a hold.
- A word found ready at its first read shows no wait on either side: a
  poll of one read that ended ready is its access alone, as a machine's
  read no repeat follows.
- A call's mark asks nothing of time and is no access: it names where a
  procedure begins, for the caller's own use.
- A mark no rule places is kept as itself and compared.

Where the accesses part, the report prints each side's entries around the
parting: from `report::AROUND` accesses before it to as many after it,
with the time asked between them, each by its record entry and, where the
side knows them, its function.

The two sides, `first` and `second`, are treated alike: a native and an
executed run, or two executed runs.
