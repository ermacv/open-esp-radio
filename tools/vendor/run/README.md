# Vendor run

The runs of a vendor's functions against our procedures. `cargo vendor-run
<comparison>` runs a vendor procedure from its pinned bytes and our
procedure that follows it, each over the same device models on a journal
of its own (`oer-tools-test-journal`, the HAL's `test-support` models), and
compares the two records. The run, the planes and their printer are the
analyzer's ([`journal-run`](../../analysis/journal-run/README.md)); this
crate holds what is specific: the functions run, our procedures, the
models' scripts, the pinned files, the names outside, the section families
of the ROM and the library, and the command. It is an executed run, beside
Blobray's static analyses ([Blobray](../../analysis/blobray-README.md)).

It is run by hand and at review. Its report goes in a pull request, as a
stand file does; it is no test and no gate. Nothing of a vendor run (a
trace, a record in full, a listing, a dump) enters git or the notes.

## The path

| Hop | Owner |
| --- | --- |
| The pinned ROM ELF, verified by its SHA-256 in the host-wide store | `oer-tools-pins-artifacts` (`cargo pins fetch --chip esp32s31 rom` writes it) |
| The pinned `libphy.a` (from `registration`), linked over the ROM by the pinned toolchain's `rust-lld` with a script this tool writes from the ROM ELF's symbol table: the ROM's global names at their addresses (a library's outside name binds to a global, never to a file's static), the three names neither defines (`phy_printf`, `sprintf`, `rtc_clk_xtal_freq_get`) at addresses no segment holds, the library's sections from the internal SRAM's origin, ESP-IDF's `.iram1` and `.dram1` beside the toolchain's; a global the ROM gives two addresses, or one a script cannot hold, refuses the link, and so does any section the script does not place; the script and the image stay in `target/vendor-run/` | `journal-run`'s `link`; the names and families this crate's |
| The ROM laid out as the evaluator's memory, by sections: code, constants, its RAM (each `.data` section's bytes, the rest zero), and the tool's 64 KiB stack below the ROM's RAM, all within the chip facts' internal SRAM, the ROM's `.stack*` as RAM; the linked library laid out the same way beside it | `journal-run`'s `image` |
| The vendor's function run: entry by symbol, `ra` the sentinel, `sp` and `s0`–`s11` given named values and checked after the return; every other register unset | `oer-tools-analysis-riscv-execute`, `Runs::base().with(M).with(C)` |
| The vendor's bus: an address a journal memory holds is its access (`JournalLog::block_at`); a half-word is refused; a call to the ROM's `ets_delay_us(n)` is taken as a hold | `journal-run`'s `run`; the hold's name this crate's |
| Our procedure, called by its real signature over `with_hardware`, its counter marking what it asks of time | `oer-chips-esp32s31-radio-phy` (the procedure made public by its comparison); the counter this crate's (`ours.rs`) |
| The two planes and their printer | `journal-run`'s `planes` and `report`; the ends and the verdict's exit code this crate's (`report.rs`) |

## Time on each side

The host's time is a convention on both sides; what both codes state
exactly is what they ask of it.

- **Ours:** a settle's sample moves the journal's time one microsecond. The
  counter marks each settle the code begins and each poll that ends
  (`WaitTally::polled`).
- **The vendor's:** a load the machine names a repeat of one that changed
  nothing (`Repeat::Unchanged`) is a sample of a wait and moves the time
  one microsecond before it reads; `ets_delay_us(n)` moves it n. Other code
  takes no time.

## The two planes

The record stays whole. A view (`planes::view`) gives each entry a plane:

| Plane | Holds | Compared |
| --- | --- | --- |
| Accesses | every write; every read that is not a sample of a wait | exactly: order and values, to the first access where they part |
| Time | a hold (n µs) and a wait for a device (its word, its bound or none, how it ended) | at each place, the number of accesses before it: every place where they differ is printed |

- A wait's first read is an access; each read after it is a sample, counted
  and printed, never compared.
- Ours: a settle whose poll ends before the next mark bounds a wait; a
  settle no poll ends is a hold.
- The vendor's: a read followed by repeats of the same word is a wait
  without a bound; a read found ready at once shows no wait.
- A mark no rule places is kept as itself and compared.

## The report and its exit code

Each case prints both ends (ours: the result and the record; the vendor's:
its return and the callee-saved registers, or the typed stop with its
program counter and function), the access plane's verdict with the first
access where the sides part and the vendor's function there, and each place
of the time plane where they differ.

| Exit | Meaning |
| --- | --- |
| 0 | both planes the same in every case |
| 1 | a plane differs |
| 2 | a side stopped before its end, a callee-saved register changed, or the tool could not run |

## Comparisons

| Comparison | Vendor | Ours | Models |
| --- | --- | --- | --- |
| `pbus-clear` | `phy_pbus_clear_reg`, complete rev0 ROM | `oer_chips_esp32s31_radio_phy::pbus_clear` | `PhyDevices`, both basebands, PBUS idle at its first read and 5 µs after each command |
| `registration` | `register_chipv7_phy`, the pinned `libphy.a` over the ROM | none: the run until its first stop | `PhyDevices`, the Wi-Fi baseband enabled, PBUS idle at its first read |

`registration` gives `init_data` and `cal_data` addresses no segment holds
and `cal_mode` `PHY_RF_CAL_FULL`: a read of either table stops the run
at its offset. Its report names the function the run stopped in, the
address it read and what that address is (a table's offset, a name
outside the library and the ROM, or nothing the run was given), the
accesses it made on the models, its delays and its waits' samples. It has
no second side and no verdict: its result is how the run ended, with its
own exit code.

| Exit | `registration` |
| --- | --- |
| 0 | the run stopped: its result, named in the report |
| 1 | it returned, with or without callee-saved registers changed |
| 2 | it could not be run |

A comparison opens its own procedure in the PHY crate (`pub`, re-exported at
the crate's root), whose argument `&mut impl SharedPhyContext` only the
holder of the PHY's state right, or the HAL's journal, is lent.
