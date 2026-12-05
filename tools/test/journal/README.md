# Register journal

`oer-tools-test-journal` is the register journal of the tests: an ordered
record of register accesses over host memory, the device models that answer
its reads, and the comparison of two runs. It stands behind
`portable/mmio`'s hooked placement (`hook::Hooked`, `Block::hooked`), which
`mmio`'s `test-support` feature gives: `mmio`
keeps the placement sealed and calls the journal on each load and store;
the journal records, answers and compares.

- **Memories.** One a hardware block, named by the test
  (`JournalLog::block`); several register blocks or parts stand over one.
- **The record.** Each access (memory, byte offset, width, direction,
  value) in its order, and the test's marks among them
  (`JournalLog::mark`): a value of the test's own type, such as a settle
  with its microseconds, which takes part in equality. A test without
  marks uses `JournalLog::new`, whose mark type is `Unmarked`.
- **Labels.** `JournalLog::label` names the step that begins at the next
  entry; a label is for the message of a difference and takes no part in
  equality.
- **Device models.** `Answers::written` is told of each write after the
  memory holds it, and `Answers::answer` answers each read. Both take
  `&self`: every block reaches the journal by `&`, so a model keeps what
  its device holds now in cells of `Copy` values and no list of what
  happened, which is the record's. `Read::history` and `Read::since_write_of`
  serve the answer types not yet replaced by models.
- **Comparison.** `compare_runs(make, first, second)` runs each side on a
  journal of its own over answers `make` builds fresh, and returns the
  first entry where the records part with the label in force there
  (`Difference`); `first_difference` compares two records.

The HAL takes the crate only under its `test-support` feature, and the
layer tests hold that no image and no library build of a product package
reaches it ([test support](../layers/README.md#test-support)).
