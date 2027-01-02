# Register journal

`oer-portable-machine-model` is the register journal of the tests: an ordered
record of register accesses over host memory, the device models that answer
its reads, and the comparison of two runs. It stands behind
`portable/machine/mmio`'s hooked placement (`hook::Hooked`, `Block::hooked`), which
`mmio`'s `test-support` feature gives: `mmio`
keeps the placement sealed and calls the journal on each load, store and
fence;
the journal records, answers and compares.

- **Instances and memories.** The journal holds one memory an instance. A hooked
  placement names its instance in its type (`Hooked<'_, JournalLog<..>, I>`), so the memory
  is made as the first block stands over it, of the instance's bytes, each word the
  journal's fill (`JournalLog::fill`), and a part cannot stand over another
  instance's. A block that lists a word outside its instance's window does not build.
  `Block::hooked_at(&log, I)` says the instance where nothing else does.
  A test of a unit makes an instance of its own (`impl Instance for Unit`).
  Two instances over one address are a fault of their test: the second has no memory,
  and no comparison of its accesses holds.
- **Regions.** A `Region` is what a model and a record know of an instance
  (`Region::of::<I>()`): its base address (an `Address<Image>` of
  `oer-portable-values-address-space`) and its bytes, by which two are the same, and a
  name for a difference's message, the last word of the type's path.
  `JournalLog::block` makes a region's memory before a block stands over it: with
  another fill than the rest, or for a reader that reaches the memories by address
  (a machine's bus: `analysis/journal-run`), which finds them by
  `JournalLog::block_at` and accesses them by `JournalLog::read_at` and
  `JournalLog::write_at`. It refuses a region that has an address of another.
- **Offsets.** A byte offset in a memory is an `Offset` of the address
  crate. `mmio` hands the journal a `usize`: one function takes its low
  32 bits, which keep every bit, since `mmio` hands only offsets below a
  memory's bytes and a region's bytes are below 2^32. A model compares an
  access with a register's generated `usize` offset through `offset!`,
  which makes the `Offset` in a const block.
- **The record.** Each access (region, byte offset, width, direction,
  value) in its order, and the test's marks among them
  (`JournalLog::mark`): a value of the test's own type, such as the
  edge of a procedure, which takes part in equality. A test without
  marks uses `JournalLog::new`, whose mark type is `Unmarked`.
- **Fences.** Code asks a fence of the block whose accesses it orders
  (`Block::order`, a generated owner's `order`): at an instance it is the
  processor's instruction (`oer-portable-machine-riscv`), in the record an
  `Entry::Fence` of its kind among the accesses. It names no memory: a fence
  orders every access round it. So two runs of which one lost a fence, or
  makes it elsewhere, part there. A fence asked of the processor and of no
  block (a hand-over in memory alone) leaves no entry, nor does one of a
  machine that is executed, so a comparison with a machine's run leaves
  fences out (`analysis/journal-run`).
- **The run's time.** A run has one time, and the code under test is lent
  the journal itself for it: its settle counter, its clock and its timer.
  What the code asks is an entry, `Entry::Asked`, with its length, where it
  was asked: a hold and a bounded poll, which the settle contract tells its
  counter as a wait begins (`SettleCounter::begin`), and a timer's wait. A
  conversion and a reading of the clock leave nothing. A sample of the
  counter moves the time one microsecond, a timer's wait to the wait's end.
  So a wait that is lost, shorter or elsewhere parts two runs.
  Each write and read carries the time as an instant of the run's clock
  (`Write::now`, `Read::now`: a `RunInstant`, the `DomainInstant` of
  `RunClock`), so a device ready after a time is ready after that many
  microseconds. The test and its models read and move it by
  `JournalLog::time`, which is no counter: what is asked goes through the
  journal. Code that waits by reading its clock until an instant has come, as
  a boot does, is lent `JournalLog::read_time`, which moves a microsecond at
  each reading. It asks nothing, so its bound is not in the record; the time it
  spent is: readings with no entry between them are one `Entry::Spun`, from the
  first to the last. A reading alone leaves none, so a poll stands in the
  record by its tries, and its bound is held by a test in which it runs out.
  Between
  two waits the code takes no device time: what depends on how long the
  code runs against the hardware is the stand's.
- **An access is named, not placed.** A test gives the typed access that it means, as the code under test would
  make it, over a `Probe`, and the journal learns the register from it: a read names every write of its register,
  by what it reads there; the store of a strobe, which nothing reads, names the stores of its value. So a test holds
  no offset, mask or shift. `JournalLog::writes_of` gives the writes of one name, `JournalLog::changes_of` those
  that changed what it reads, and `JournalLog::told` every write of the record, each by the one of the test's names
  that is its own: a write that none names fails. The first choice for a write stays the typed writers on the other
  side of `compare_runs`; a vendor's word that no field tells apart goes there by `JournalLog::store_whole`, cited.
  One entry of a record is read by `Access::by`, and its place, `Place`, is compared and gives no number; a list of
  places is made of the generated offsets (`Place::at`), and a store of a cited word is `Place::stores`. A record is
  made once more on another journal by `JournalLog::repeat`, whose words then say what each store left
  (`JournalLog::stands_at`). The numbers themselves are for the comparison with the vendor's code alone
  (`Access::with_numbers`), and the layer tests hold that.
- **Labels.** `JournalLog::label` names the step that begins at the next
  entry; a label is for the message of a difference and takes no part in
  equality.
- **Device models.** The memory of a block is what its device holds, and its
  model is lent those words (`BlockWords`): `Answers::read` before a read, to put there
  what the read finds, and `Answers::written` behind a write, which stands there
  already. It is lent the block of the access and no other. So a model keeps no
  copy of its words, a reset puts its block at the reset values, and
  `JournalLog::word` and `JournalLog::memories` give what the device holds, its
  status bits as they were read last among them. Both methods take
  `&self`: every block reaches the journal by `&`, so what a device holds beside
  its words stands in cells of `Copy` values, with no list of what
  happened, which is the record's. An access carries its word and the run's
  time; what a device needs of another, the composition that holds both passes
  it by name, and a composition routes each region's accesses to that region's
  one model.
- **What stood there before.** A test says by `JournalLog::lend` what an earlier
  stage left in a block. It is no entry of the record, and no model takes it for
  a write.
- **What is off.** The facts of a block (`BlockFacts`) name the gate and the power behind which its registers stand and the
  reset lines that erase them, where a source shows either. An access behind a shut gate or without the power, or to a block held in its
  reset, is the failure of the test, with the block, the control and the step in its words; so is one that the chip
  would lose in silence. An order that reaches such a word and is known to lose it is said by the device's model
  (`Answers::lost_with_the_clock_shut`), with its `SOURCE:`: the store is recorded and holds nothing. As all lines of a
  block come to be held, its words go to their reset, a bit that the hardware alone writes is unknown again, a word
  that stands through the reset stays, and the model is told (`Answers::reset`). A line of which the facts say
  nothing is a test's own (`Answers::resets`). A test's fill says every bit of its blocks, a gate's too, and nothing
  is judged by them.
- **Where a run begins.** The chip of a journal runs, every gate is open and every power on: an operation stands inside a level that
  somebody else set up. A run that has a start says `JournalLog::begins_at_the_reset` before its first block, and
  opens what it reaches.
- **Who comes between.** `preempted::Preempted` stands before a journal, passes each access on and lets the test's
  `Preempts` come behind it: time passes, a cause rises, the handler enters, whose own accesses go to the journal.
  `every_moment` makes the run once for each of its steps. So an order that matters only to who interrupts it is
  tested: that a word is forgotten before the calculation that tells it anew.
- **Comparison.** `compare_runs(make, first, second)` runs each side on a
  journal of its own over answers `make` builds fresh, and returns the
  first entry where the records part with the label in force there and the
  registers of both sides by the facts of their models
  (`Difference`); two runs that made nothing fail the test, for nothing was compared; `first_difference` compares two records.
  `compare_runs_by(make, view, first, second)` compares a view of each
  record instead: the caller's function of the entries, giving each entry
  it keeps with the place of the record's entry it stands for (an
  `EntryIndex`, the type a reader names an entry by beside a list of its
  own), so the difference keeps the step's label.

## What a record cannot show

A test on the journal holds what the code writes, in which order and what it
asks of time, and its ways out of a failure. It proves none of these:

| What | What shows it |
|---|---|
| That the expectation reads the vendor or the document rightly: its author wrote both sides | the vendor's own function run over the same models (`analysis/journal-run`) |
| That the hardware does what a model says. A model's rule has a source, or says that it is made up | a run on a board, and its record |
| That a word nobody models answers so. It reads as it was written, also where the hardware changes it, ignores the write or answers zero | a reading on a board |
| That a block's clock runs and its reset is over, where the facts name no gate or line of it: such a block answers here. On a chip the access is lost, or the hart stops at it | a run on a board, and its record in the facts |
| A bus fault, a cache, the order in which a device sees memory. A fence is an entry; that it suffices is not | the argument at its site, and a run on a board |
| Another hart that comes between two accesses, and a handler where no test lets one in | a run on a board |
| How long the code runs. It takes no time here but in its waits | a measurement on a board |
| Whether a calibration's result is good, or what the radio sends | instruments, or another radio |

The pointers of a test are the host's, 64 bits wide.

The chip's packages take the crate only under its `test-support` feature, and the
layer tests hold that no image and no library build of a product package
reaches it ([test support](../../../tools/test/layers/README.md#test-support)).
