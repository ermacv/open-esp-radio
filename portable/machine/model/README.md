# Register journal

`oer-portable-machine-model` is the register journal of the tests: an ordered
record of register accesses over host memory, the device models that answer
its reads, and the comparison of two runs. It stands behind
`portable/machine/mmio`'s hooked placement (`hook::Hooked`, `Block::hooked`), which
`mmio`'s `test-support` feature gives: `mmio`
keeps the placement sealed and calls the journal on each load, store and
fence;
the journal records, answers and compares.

- **Regions and memories.** A `Region` is a value made once from the
  instance it stands for: its base address (an `Address<Image>` of
  `oer-portable-values-address-space`) and bytes, and a name for a difference's
  message alone; it names no kind of contents. `Region::new` refuses a
  region that does not end inside the 32-bit space, so a const item makes
  one or the build fails. The journal holds one memory a region
  (`JournalLog::block`); several register blocks or parts stand over one.
  A model knows a block by its region, never by its name.
  `JournalLog::block_at` gives the memory that holds an address, with the
  address's offset in it, and `JournalLog::read_at` and
  `JournalLog::write_at` access it there, for a reader that reaches the
  memories by address (a machine's bus: `analysis/journal-run`).
- **Offsets.** A byte offset in a memory is an `Offset` of the address
  crate. `mmio` hands the journal a `usize`: one function takes its low
  32 bits, which keep every bit, since `mmio` hands only offsets below a
  memory's bytes and a region's bytes are below 2^32. A model compares an
  access with a register's generated `usize` offset through `offset!`,
  which makes the `Offset` in a const block.
- **The record.** Each access (region, byte offset, width, direction,
  value) in its order, and the test's marks among them
  (`JournalLog::mark`): a value of the test's own type, such as a settle
  with its microseconds, which takes part in equality. A test without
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
- **The run's time.** A run has one time, `JournalLog::time`: a counter
  of one cycle a microsecond that the code under test is lent as its
  settle counter, clock and timer. A settle's or a timed poll's sample
  moves it one microsecond, a timer's wait to the wait's end. Each write
  and read carries it as an instant of the run's clock (`Write::now`,
  `Read::now`: a `RunInstant`, the `DomainInstant` of `RunClock`), so a
  device ready after a time is ready after that many microseconds of its
  own count.
  Between
  two waits the code takes no device time: what depends on how long the
  code runs against the hardware is the stand's.
- **Labels.** `JournalLog::label` names the step that begins at the next
  entry; a label is for the message of a difference and takes no part in
  equality.
- **Device models.** `Answers::written` is told of each write after the
  memory holds it, and `Answers::answer` answers each read. Both take
  `&self`: every block reaches the journal by `&`, so a model keeps what
  its device holds now in cells of `Copy` values and no list of what
  happened, which is the record's. A read gives a model its word as
  written (`Read::written`) and the run's time, nothing else: what a
  device needs of another, the composition that holds both passes it by
  name, and a composition routes each region's accesses to that region's
  one model.
- **Comparison.** `compare_runs(make, first, second)` runs each side on a
  journal of its own over answers `make` builds fresh, and returns the
  first entry where the records part with the label in force there
  (`Difference`); `first_difference` compares two records.
  `compare_runs_by(make, view, first, second)` compares a view of each
  record instead: the caller's function of the entries, giving each entry
  it keeps with the place of the record's entry it stands for (an
  `EntryIndex`, the type a reader names an entry by beside a list of its
  own), so the difference keeps the step's label.

The HAL takes the crate only under its `test-support` feature, and the
layer tests hold that no image and no library build of a product package
reaches it ([test support](../../../tools/test/layers/README.md#test-support)).
