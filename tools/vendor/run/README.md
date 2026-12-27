# Vendor run

The runs of a vendor's functions against our procedures. `cargo vendor-run
<comparison>` runs a vendor procedure from its pinned bytes and our
procedure that follows it, each over the same device models on a journal
of its own (`oer-portable-machine-model`, the chip's models in
`soc/espressif/esp32s31/testing/models`, the HAL's parts over the journal by its
`test-support`), and
compares the two records. The run, the planes and their printer are the
analyzer's ([`journal-run`](../../../analysis/journal-run/README.md)); this
crate holds what is specific: the functions run, our procedures, the
models' scripts, the pinned files, the names outside, the section families
of the ROM and the library, and the command. It is an executed run, beside
Blobray's static analyses ([Blobray](../../../analysis/blobray-README.md)).

It is run by hand, at review and once a day in CI ([Every comparison,
once a day](#every-comparison-once-a-day)). Its report goes in a pull
request, as a stand file does; it is no test and no gate. Nothing of a
vendor run (a trace, a record in full, a listing, a dump) enters git or
the notes.

## The path

| Hop | Owner |
| --- | --- |
| The pinned ROM ELF, verified by its SHA-256 in the host-wide store | `oer-build-pins-artifacts` (`cargo pins fetch --chip esp32s31 rom` writes it) |
| The pinned `libpp.a`, for the pairs of the MAC | the same `link`, its missing names at zero (`Missing::AtZero`) |
| The pinned `libphy.a` (from `registration`), linked over the ROM by the pinned toolchain's `rust-lld` with a script this tool writes from the ROM ELF's symbol table: the ROM's global names at their addresses (a library's outside name binds to a global, never to a file's static), bound as [the vendor's firmware binds them](#names-as-the-firmware-binds-them), the three names neither defines (`phy_printf`, `sprintf`, `rtc_clk_xtal_freq_get`) at addresses no segment holds, the last answered, the library's sections from the internal SRAM's origin, ESP-IDF's `.iram1` and `.dram1` beside the toolchain's, the comments, unwind tables, the GNU property note and the RISC-V attributes (`rust-lld` makes one of each itself, `<internal>`) discarded; a global the ROM gives two addresses, or one a script cannot hold, refuses the link, and so does any section the script does not place; the script and the image stay in `target/vendor-run/` | `journal-run`'s `link`; the names and families this crate's |
| The ROM laid out as the evaluator's memory, by sections: code, constants, its RAM (each `.data` section's bytes, the rest zero), and the tool's 64 KiB stack below the ROM's RAM, all within the chip facts' internal SRAM, the ROM's `.stack*` as RAM; the linked library laid out the same way beside it | `journal-run`'s `image` |
| The vendor's function run: entry by symbol, `ra` the sentinel, `sp` and `s0`–`s11` given named values and checked after the return; every other register unset | `oer-analysis-riscv-execute`, `Runs::base().with(M).with(C)` |
| The vendor's bus: an address a journal memory holds is its access (`JournalLog::block_at`); a half-word is refused; a call to the ROM's `ets_delay_us(n)` is taken as a hold; a call to an answered name returns its answer in `a0` (`rtc_clk_xtal_freq_get`: the crystal's frequency in MHz, from the HAL's `XTAL`) | `journal-run`'s `run`; the names and the answer this crate's |
| `registration`'s arguments: `init_data` read from the pinned `esp_phy/esp32s31/phy_init_data.c` (each entry a literal or `LIMIT` over `CONFIG_ESP_PHY_MAX_TX_POWER`'s Kconfig default), laid as constants; `cal_data` zeroed, as data; both beside the image | this crate's `init_data` and `registration`; the segments `journal-run`'s `Image::give` |
| Our procedure, called by its real signature over `with_hardware`, its counter marking what it asks of time | `oer-soc-espressif-esp32s31-drivers-radio-phy` (the procedure made public by its comparison); the counter this crate's (`ours.rs`) |
| The two planes and their printer | `journal-run`'s `planes` and `report`; the ends and the verdict's exit code this crate's (`report.rs`) |

## Names as the firmware binds them

The ROM and a library both define many names. ESP-IDF's scripts of the ROM's
names (`components/esp_rom/esp32s31/ld/`; pinned are the common one and the
radio's four, and the others assign no name of the two libraries) say which copy a firmware runs: a name a script
assigns is the ROM's, also where a library defines it; every other global of
the ROM yields to the library's, so the names Espressif patches, commented out
there, run the library's. Of `libphy.a`'s names one is assigned
(`phy_fe_reg_update`), of `libpp.a`'s 291.

A script gives most functions the address of a slot in the ROM's table of
jumps. The link binds the name to the function itself, whose name the reports
print, after it checked that the slot jumps there; a script of another ROM, or
a statement that is no assignment, refuses the link.

A **weak** function of a library is the one thing the scripts do not settle: a
firmware may link its own definition (ESP-IDF's `esp_phy` gives
`phy_set_tsens_power` and `phy_get_tsens_value`, `libcoexist.a` the grant's
two), and the run has the library's. Each report names the weak functions its
run called.

## Time on each side

The host's time is a convention on both sides; what both codes state
exactly is what they ask of it.

- **Ours:** the code is lent the journal's own time, which records each hold,
  each bounded poll and each timer's wait it asks for, where it asks; a
  settle's sample moves it one microsecond. The counter marks each poll that
  ends, with its reads and whether it was ready (`WaitTally::polled`).
- **The vendor's:** a load the machine names a repeat of one that changed
  nothing (`Repeat::Unchanged`), of the word the last read recorded, is a
  sample of a wait: it moves the time one microsecond before it reads, the
  models answer it, and the journal does not record it. The samples are
  counted, and their count is one entry. `ets_delay_us(n)` moves the time
  n. Other code takes no time.

## The two planes

The record stays whole. A view (`planes::view`) gives each entry a plane:

| Plane | Holds | Compared |
| --- | --- | --- |
| Accesses | every write; every read that is not a sample of a wait | exactly: order and values; the first access where they part, and every block where they part ([Every parting](#every-parting-the-blocks)) |
| Time | a hold (n µs), a timer's wait (n µs) and a wait for a device (its word, its bound or none, how it ended) | over the whole run, each place put by the blocks of the plane of every access ([The time plane](#the-time-plane)): a hold and a timer's wait by their length, a wait by its word and how it ended and by its bound where both sides state one; every place where they differ is printed with the vendor's function there, and a parted block's places are counted with it, not compared |

- A wait's first read is an access; each read after it is a sample, counted
  and printed, never compared.
- Ours: a settle whose poll ends before the next mark bounds a wait; a
  settle no poll ends is a hold.
- The vendor's: a read followed by repeats of the same word is a wait
  without a bound; a read found ready at once shows no wait.
- A settle the next mark of which is a poll's start is a hold before the
  poll, never its bound.
- A word found ready at its first read shows no wait on either side: a
  poll of one read that ended ready is its access alone, as a machine's
  read no repeat follows.
- A mark no rule places is kept as itself and compared.

## Every parting: the blocks

Past the first parting both planes are compared on, as two lists of
accesses: every access of the accesses plane, and its writes alone. The
vendor's record is cut into procedures where its run marks a call of a
named parent (`Calls::marked`: `registration` names
`registration::PARENTS`, a comparison after it names its family's
function); our record has no marks of its own, and our border of each
procedure is taken from the vendor's (`blocks`):

- where our accesses from our border are the vendor's procedure, access
  for access, the border is carried past it;
- where they part, our next border is the first place after the parting
  that holds the opening of a later procedure of the vendor's: its first
  `blocks::OPENING` accesses, or as many more as it takes for the same
  search in the vendor's own record to find the procedure itself and
  nothing before it, so that a run of a repeated helper (a bus
  transaction) is no opening. Of the later procedures our record holds,
  the one held first gives the border; the procedures between are in the
  block;
- where no later opening is found, the block runs to the records' ends,
  and the report says so.

No general alignment is made: what lies between two borders is one block,
less the accesses both sides share at its start and at its end. Each
block prints the vendor's procedures it lies in, each side's count, its
kind (ours only, the vendor's only, the same words with values that
differ, the same accesses in another order, or other) and how its end
was found, then each side's `report::AROUND` accesses before it, its
first `report::SHOWN` accesses marked `|`, and `report::AROUND` after
it, by their record entries, the vendor's in their functions. Any block
makes the verdict differ.

## The state

Each side's models are read at its entry's start and at its end: every
journal memory's words (the MMIO registers as the run left them) and every
analog register written behind the bus with its last byte. A word or a
register either side changed between its start and its end is compared by
its value at the end; what neither entry changed, the state each inherited
(a second entry's registration), is not. A state that differs makes the
verdict differ.

## Spans of kind "same result"

A procedure of ours that departs from the vendor's order but not from its
result is a span: `registration` and `pass-forced` name one, the TX DC
search through the power detector, our `tx_dc_pwdet_search` against the
vendor's `phy_txdc_cal_pwdet_new`. Our counter marks its two edges as the
PHY tells them (`WaitTally::span`: `Mark::SpanBegan` before its first
access, `Mark::SpanEnded` after its last on any way out); the vendor's
run marks a call of the function and that call's return
(`Calls::span`). The nth span of ours pairs with the nth of the vendor's.

- Inside a pair neither plane is compared: each side's writes, reads,
  waits with their samples, and holds are counted and printed.
- At a pair's end, each word either side wrote inside it is compared by
  its last value there, read from the side's own record; a word one side
  wrote and the other did not parts the pair, and every word that parts
  it is printed.
- The device models' analog registers are taken at each edge on both
  sides (ours by the counter at `WaitTally::span`, the vendor's by the
  run's `at_edge`); each register either side's models changed between
  a pair's edges is compared by its byte at the end, and every one that
  parts it is printed. A span without both edges taken is not the same.
- Outside the spans both planes are compared as before.
- Where the two sides mark unequal counts of spans, nothing pairs, the
  planes are compared whole and the verdict differs.

The verdict is the same only where every pair's state at its end is the
same as well. Nothing names a register or a range exempt: what a span
leaves out is what its procedure does. A case that names no span is
compared as before.

## Pairs

A pair exists for a procedure in which ours departs from the vendor by
decision, and for no other (`src/pairs.rs`, one module a pair under
`src/pairs/`). It is a value: the vendor's function by its symbol, our
procedure, the vendor's start, its cases (each the models' script), the
names of its stated differences, and its expectation.

- **The start** of a ROM function (`Start::RomInLibrary`): the
  library-linked image, the library's `phy_get_romfunc_addr` run first (it
  writes the library's bus leaves into the ROM's function table,
  `rom_phyFuns`), and the ROM's PHY state pointer `phy_param_rom` on a
  zeroed block of the pair's. Each pair says, with its `SOURCE:`, which
  fields of that block its function reads, and that it writes them first.
- **The steps** of each side: the journal's view with each write of a host's
  control word read as its command of the analog bus (`bus_view`), the
  busy polls of that word left out, every other access, and the time asked
  between them (holds, timers' waits, waits for a device). Time is compared
  by what it asks, as the time plane compares it. The hosts answer idle at
  their first read: a host busy for a time is each side's clock's
  convention (ours samples its settle before its first read, the vendor's
  machine reads at once), and a wait would show on one side alone.
- **The structures** (`Pair::structures`): where the function works over
  memory the hardware reads and not over registers, the pair gives the
  vendor's side its structures at the pair's addresses and reads, after the
  return, the octets it compares; ours gives the same octets of its own.
  They follow the side's other steps.
- **The pointers** (`Pair::pointers`): a pointer of the vendor's data the
  function reads through, by its symbol, and what the vendor's own start
  leaves it at: an object of the image, by its symbol, or a structure the
  pair gives, by its address (`Pointee`).
- **The data** (`Pair::data`): a word of the vendor's data that is no pointer
  and that another part of the firmware fills, by its object's symbol, its place
  there and its value.
- **The stack** (`Pair::stack`): the run stops where the code reads an octet of
  its stack that nothing wrote. Where the vendor's function reads such octets
  and uses none, the case says what they hold, and the pair has the case twice,
  with two octets: the same steps show it.
- **A call through a table of functions** (the operating system's,
  `g_osi_funcs_p`) is answered by giving the table: its memory is a structure
  of the pair, its members' code another, two or three instructions each, and
  the machine runs them as the vendor's own. A member the pair does not give
  is zero, so a call of it stops the run. A name of another library lies at
  such code by the image's list of outside names, which stands before the
  ROM's.
- **The answer** (`Pair::answers`): where the function computes a value and
  touches nothing, its `a0` at the return is its last step, and ours gives
  its own.
- **The answered calls** (`Pair::answered`): where the departure lies in a
  level's set-up and take-down, the pair is the level's frame. The
  vendor's function runs with the procedure between the frame's edges
  answered (each call returns its stated `a0` and is not run, as the
  interpreter answers `ets_delay_us`), and ours is the level made by its
  opened constructor around the part of that procedure the vendor runs
  unanswered; neither side runs the answered part.
- **The expectation** (`Pair::expected`) is computed from the vendor's
  steps: each stated difference with its reason and its `SOURCE:` in the
  pair's module, every other step the vendor's exactly. It is never a list
  written out by hand, and nothing of a pair lies in the product: the
  procedure carries no mark.

A case holds only where both sides ended well: ours without a failure, the
vendor's returned with its callee-saved registers as given. Otherwise it is
`STOPPED`, whatever its steps, and counts as one that parts. A name the pair
answers, a pointer or an object that the image lacks refuses the pair.

`cargo vendor-run pair [NAME]` runs one pair or every pair: per case,
whether ours is the expectation, and where not, the vendor's steps, ours
and the expectation. Exit 0 where every case holds, 1 where one does not, 2
where a pair is refused or the tool could not run.

| Pair | Vendor | Ours | Stated differences |
| --- | --- | --- | --- |
| `tsens-temp-read` | the ROM's `phy_tsens_temp_read` | `observe_temperature_with_hal` | a DAC outside the table ends the read with a fault, where the vendor reads past its table; that of a tracking pass stands before the pass and not at its end |
| `open-i2c-xpd` | the library's `phy_open_i2c_xpd_new` | `open_i2c_xpd`, `open_i2c_power` | the I2C tie's release writes nothing and its set reads nothing; the SAR I2C's power is the sensor's; the SDM poll counts its samples |
| `dis-hw-set-freq` | the library's `phy_dis_hw_set_freq_new` | `disable_hardware_frequency` | the MAC's microsecond counter is not read |
| `tsens-read-init` | the library's `phy_tsens_read_init` | `TemperatureDevice::power_on_for_registration` | `phy_set_tsens_power` is ESP-IDF's override, from its source; the override's range write is the reading's; in a registration it stands before it |
| `txdc-pwdet` | `phy_txdc_cal_pwdet_init`, every call it makes answered | `TxDcPwdetFields` within, the SAR's mode between | the two fields not read at the entry; the exit writes 0x64 and 0x50 in place of the read ones |
| `ampdu-delimiters` | the ROM's `ppProcTxSecFrame`, the count of an HT subframe's empty delimiters | the port's `TxFree::link_aggregate` | the minimum is what the aggregate's rate sends in the spacing; the count is rounded up |
| `he-ampdu-length` | the ROM's `rx11AXRate2AMPDULimit`, its table for a TXOP of zero, the thirty entries | `PhyRate::max_psdu_within` of the rate's `max_txtime` | the PPDU lasts up to the PHY's 5.484 ms, not 3.5 ms |
| `he-leave` | libpp's `hal_he_set_bss_color`, the last call of a leave | `Mac::clear_he_association` | the match of the BSSID and the bitmap of the colors go in the same operation; both color enables are set, and the identifier and all that an association wrote are as the start leaves them |
| `he-packet-padding` | libpp's `hal_he_set_packet_padding_us`, three numbers and the first of five unlike ones | `Mac::set_he_packet_padding` | each constellation has the padding that the peer asks for it |
| `he-rts-threshold` | libpp's `ic_set_he_rts_threshold_bytes_tab`, then the ROM's `ic_get_he_rts_threshold_bytes` over its table: nine thresholds with each HE-MCS, the guard intervals and the paddings in turn | `cost::longest_below` | the answer has its signal extension; an exchange exactly as long as the threshold is protected; the packet extension is the longest; no result is kept in a half-word |
| `bt-tx-pwctrl` | `phy_bt_tx_pwctrl_init`, the TX power's search and its index answered | `BluetoothTxPowerLevel` within, its paths and DC codes between | the control's two bytes not read at the entry; the exit writes the registration's byte in place of the read ones |
| `mac-quiet` | libpp's `hal_mac_deinit`, no target wake time running (answered) | `WifiMacHal::quiet` | the activity is not read before the request; the poll of the activity has a bound |
| `chain-taken-back` | libpp's `lmacStopTransmit` over a queue that waits | `Mac::take_back_mac_tx` | VALID is asked first; an edge and a collision that rose meanwhile are cleared |
| `chain-on-air` | the same over a queue whose chain the MAC has | the same | nothing is written over a chain that is on the air |
| `single-ended` | libpp's `lmacProcessTxComplete` over a frame alone that its ACK answered, the frame's way on answered | `Mac::mac_tx_ends`, `Mac::take_mac_tx_completion` | the collisions and the timeouts are read with the completions; a word is read once, and one whose value nothing takes is not |
| `aggregate-ended` | the same over an aggregate that a BlockAck answered | the same with `Mac::take_mac_block_ack_completion` | the same, and the BlockAck is read before the completion is acknowledged, with whether it came |
| `mac-start` | libpp's `hal_init`, the operating system's table given | `ResetMac::begin_cold_start`, `StartingMac::look`, `ReadyMac::configure`, `PreparedMac::open` | the walker is off first; the core is held; the first bank opens last and for the causes with a handler alone, the second stays closed; the receive buffers' words and two shared words are their owners', and of the first the MAC's two limits hold the image's DMA memory, where the vendor's hold the whole SRAM; the powers are written behind the preparation, before the core opens; reads nothing takes are left out; the interface addresses follow and both contexts are closed |
| `move-powers` | libpp's `hal_init_tx_pwr`, the PHY's power of a rate given | `OpenMac::set_powers`, then `OpenMac::resume` | the MAC is let go behind its powers, where the vendor lets it go before them |
| `mac-stop` | libpp's `hal_deinit` | the halt's close of the MAC's two banks and the key table's erasure | four words are left to the block's reset, which ends every stop of ours; the bank's part is not cleared before the whole; the causes are cleared behind the mask, by a sample; the second bank is closed; the key table is erased |
| `mac-tx-program` | libpp's `hal_mac_tx_set_ppdu`, a frame's structures given: a non-HT PPDU answered by an ACK, by a BlockAck and by nothing; an HT and an HE A-MPDU, HE's with the stack's unwritten octets zeros and ones; an HT MPDU alone, with an RTS asked for and without; an HE one alone under software's HE Control, and without it for a traffic identifier that the vendor arms for a Trigger and for one that it does not | the unit's `Mac::program_ppdu` | the BSS color is the program's, not read back; nothing is armed for a Trigger; an RTS is asked for after the contention's words |
| `rx-agreement-added` | libpp's `hal_agreement_add_rx_ba`, a station's agreement in each of the eight entries | `writes::add_agreement` | every store follows a read of its word; nothing is read back for a log; the MAC counts the TID, behind the entry |
| `rx-agreement-ended` | libpp's `hal_agreement_del_rx_ba`, a station's agreement taken out of an entry | `writes::end_agreement` | the MAC counts the TID no more, before the entry goes; every store follows a read of its word; nothing is read for a log |
| `rx-agreement-moved` | libpp's `hal_agreement_clr_rx_ba`, a running agreement moved to another window | `writes::end_agreement`, then `writes::add_agreement` | the agreement is ended and added again, each word of its entry left as the vendor leaves it; every store follows a read of its word; the MAC does not count the TID between the two |
| `key-installed` | libpp's `wDev_Insert_KeyEntry`, a CCMP key of each kind in the entries that the port gives it | `LinkWrites::install_pairwise`, `LinkWrites::install_group` | the entry's ten words are zeroed first; the entry is valid once its key is whole |
| `key-end` | libpp's `hal_crypto_clr_key_entry` | `LinkWrites::remove_key` of an interface's last key, its reception off | the MAC's local time is read behind the entry, by which a frame that began under the key is told; the interface's cipher word is the cold start's again |
| `systimer-target` | the ROM's `systimer_hal_set_alarm_target`, its conversion of a time given as the identity | `SystimerTarget0`'s `AlarmTarget::load` | the comparator is not switched off around its load; the target's words are read, and their bits without a field kept |
| `rate-evaluated` | `rcUpdateRate` over a controller laid as memory, an HE link's, in twenty-one states | the rate policy's `RateControlState::evaluate` | it is evaluated as an exchange ends, not as the next frame is picked; an SNR below zero gives nothing of the share back |
| `rate-good` | `TRC_PER_IS_GOOD`, on both sides of each of its edges | the rate policy's `is_good` | an SNR below zero gives nothing of the share back |
| `rate-highest` | `rcGet11AXHighestRateIdx`, each rate of its table | the record that the rate policy's `StaRateControlAssociation` begins an HE link at | a peer of HE-MCS 0 to 7 begins at the record of HE-MCS 7, not 8 |

The MAC's pairs run in an image of their own: the pinned `libpp.a` linked over
the ROM, the names only other libraries define at address zero, which no
segment holds, so that a run that reached one would stop there. `systimer-target`, a function
of the ROM alone, runs in that image too. `mac-start` runs
the library's `wdev_funcs_init` first, which fills the ROM's table of the MAC's
functions, and so do `mac-tx-program`, `move-powers`, `single-ended` and
`aggregate-ended`; nothing runs before the others.

**In a whole run** the vendor's run marks each call of a pair's function
(`Mark::PairedBegan`, `Mark::PairedEnded`), and the pair's expectation stands
over the vendor's steps of that call (`src/standing.rs`). Ours is compared
with it step by step, as the pair compares its own runs, time included:

- Where ours lies is what the blocks say: between them the sides make the same
  accesses. A call with the blocks that touch it, and the calls and blocks
  those touch, is one region: two departures in a row are compared together.
  What lies in a region outside the calls is expected as the vendor made it.
- A region where ours is the expectation leaves both views. One where it is not
  stays in the planes, and the report names the first step that differs, each
  side's. So nothing in a paired call is let through but what its pair states:
  the procedure between the edges of a frame, which the pair's own runs answer,
  is compared here.
- **An operation that ours makes before the compared part** is stated by its pair as well
  (`pairs::Before`): the vendor's function whose run it is, in which it is the last call of the
  pair's function, and the decision. At that call ours is to make nothing; the pair's
  expectation over the call's steps is held against all that ours made between what the comparison runs
  first and the compared part, step by step. The vendor's state at its end is taken as it would be with the call
  made there: a word or an analog register that the call wrote and another step wrote as well holds what
  that step wrote last.
- An expectation over a whole run has that call's steps alone. Where a pair's
  start states a value the run has of its own, the pair says how the steps show
  it (`Expected::Start`); one that needs its case (`Expected::Case`) does
  not stand in a whole run.

## Declarations

The kinds of difference below are declared where they arise, and what they
explain is not compared. Each goes as its procedure gets a pair.

**A departure of ours.** Where ours departs from the vendor's operations by
the owner's word (an operation left out under `CLAUDE.md`'s `REDUNDANT:`
rule, or one done differently), the PHY declares it: a variant of
`wait::Departure` names the stand record and the owner's word,
and its `accesses()` what a comparison admits there: the vendor's function
or the procedure its accesses are made in, their kinds (reads, or reads and
writes) and count at most, the count of ours in their place at most (zero
for an operation left out), and how many of our accesses lie between the
mark and that place. Ours calls `WaitTally::departed` there, which does
nothing on hardware; our counter marks `Mark::Departed`. No address is in
this tool.

**A fault of the vendor's model.** A weak function of the vendor's library
that the product's link replaces by its own, and the vendor's model runs
as it is, is declared here (`registration::OVERRIDES`): its name, the
replacement with its source, and the accesses of ours one call admits at
most. The vendor's run marks each call of it, `Mark::Overridden`; ours
runs the replacement. This is no departure of ours.

Before the planes are compared, each block of the plane of every access
is walked, taken back over the accesses both sides share before it (the
operation left out may look like ours that follows it). The two sides are
the same access for access, but where a mark admits accesses, once, at the
place it names: a mark of ours the vendor's next accesses as its
declaration bounds them, each made in its function (by the code that made
it, or within the procedure of that name) and of its kinds, and ours in
their place, one access at least; a mark of the vendor's its declaration's
count of ours. Every way of so explaining a block is tried; a block
explained whole is declared, its admitted accesses (with the time between
them) leave their side's view, and every plane is compared without them.
A block of writes whose accesses' block other accesses part is walked on
its own by the marks left, a mark's place being at most as far as it
names. A block not so explained stays a block and parts.

The report names each declaration, its marks and the accesses admitted. A
mark of ours that admits nothing parts: the declaration no longer holds,
or another difference stands in its block. A call of an overridden
function at which ours makes nothing more (the replacement found its work
done) is named and parts nothing.

## The time plane

A place of time lies after a number of accesses of its side's view, the
declarations' admitted accesses and the spans gone. Between two blocks of
the plane of every access the sides make the same accesses, one for one:
a place there has its counterpart on the other side, as far from the start
of that run of shared accesses, and the two are compared. A block owns its
places from its first access's to its last's, both borders included: what
each side asked of time in a block that parts is counted with that block
and not compared. The places before the first access and after the last
are compared where no block borders them. A departure's time between its
first admitted access and its last is its declaration's, as its accesses
are.

The report prints `time` with the places compared and each place where
they part: our place and the vendor's (after so many accesses of each
view), the vendor's function there, and what each side asked. Then each
parted block's places of each side. A parting of time keeps the verdict
from the same, as a block does.

## The report and its exit code

Each case prints both ends (ours: the result and the record; the vendor's:
its return and the callee-saved registers, or the typed stop with its
program counter and function), the access plane's verdict with the first
access where the sides part and the vendor's function there, every block
of each plane where they part, and the time plane over the whole run.

| Exit | Meaning |
| --- | --- |
| 0 | both planes the same in every case |
| 1 | a plane differs |
| 2 | a side stopped before its end, a callee-saved register changed, or the tool could not run |
| 3 | both sides ran and neither made an access: nothing was compared, which is not the same |

## Every comparison, once a day

`cargo vendor-run all` runs every comparison, each with its arguments'
defaults (the comparisons are the command line's subcommands, so a new one
joins), and every pair, and prints two Markdown tables: each comparison's
exit code, its access blocks, its write blocks, its state parts (the state's
differences: the words and the analog registers either side changed whose
values at the end differ, counted together) and its time's partings (a pbus-clear's cases added); each pair's exit code, its cases, how many part
and its stated differences, counted, so that the list of pairs and what it
lets through is seen. A pair's row in `table.tsv` is named
`pair:<name>`; its report is `pair-<name>.txt`. `--out DIR` writes each comparison's report
(`<comparison>.txt`) and the table's rows (`table.tsv`, a line each:
comparison, exit code and the four counts, `-` where a comparison could
not run) into `DIR`. `--since FILE` reads the rows of an earlier run and
marks each comparison whose exit code or counts changed, a new one and
one gone; rows it cannot read are said so and mark nothing. Its exit code
is 0 whatever the comparisons found, 2 where it could not write or read a
file it was named. `cargo vendor-run pins` prints the ids of the pinned
artifacts the comparisons read, for `cargo pins fetch --chip esp32s31`.

CI's `vendor-run` job runs it once a day on `main` and by hand: it fetches
those pins from their public sources, takes as its base the `table.tsv` of
the job's artifact (`vendor-run`) of the latest run of `main` that has one,
writes the marked table into the run's summary and keeps the reports and
the rows as its own artifact. It is a report, never a gate: the job fails
only where the tool could not run.

## Comparisons

| Comparison | Vendor | Ours | Models |
| --- | --- | --- | --- |
| `pbus-clear` | `phy_pbus_clear_reg`, complete rev0 ROM | `oer_soc_espressif_esp32s31_drivers_radio_phy::pbus_clear` | `PhyDevices`, both basebands, PBUS idle at its first read and 5 µs after each command |
| `registration` | `register_chipv7_phy`, the pinned `libphy.a` over the ROM | `register_state` | `PhyDevices`, the Wi-Fi baseband enabled, PBUS and the analog master idle at their first read, the analog devices settled, the frequency synthesizer ready at its first read, the eFuse block reading zero; the power detector reading a parabola over the forced DCO codes, its least as `--detector` says (`near`, the default: 261 and 253, within a spacing of the search's start 256; `far`: 276 and 239, beyond it; `quiet`: every sample zero) |
| `dcode` | the ROM's `phy_dcode_cal_init`, no argument, after the registration: on the ROM alone it reads the ROM's PHY state pointer, zero before a registration | `dcode`, after `register_state` | as `registration` |
| `close` | `phy_close_rf`, after the registration: its temperature read first | `observe_temperature_with_hal` then `execute_rf_close_with_hal`, as our owner's `close` runs them, after `register_state` | as `registration` |
| `wake` | `phy_wakeup_init`, after the registration and `phy_close_rf` | `execute_rf_wake_with_hal`, after `register_state` and our close | as `registration` |
| `channel` | `phy_chip_set_chan(11, 0)`, after the registration | `channel`, channel 11, bandwidth image 0, the outermost force depth | as `registration` |
| `pass` | `phy_param_track_tot(1, 0)`, after the registration | `pass`, decided by the vendor's thresholds (RFPLL 15, TX power 10, calibration 30) on our measurement made before the compared part, which the pair `tsens-temp-read` holds there | as `registration` |
| `pass-forced` | `phy_track_temp_debug(2, 0)`, then `phy_param_track_tot(1, 0)`, after the registration: the calibration's threshold zero, both its branches due | `pass`, decided as `pass` with the calibration's two branches told to run | as `registration`, `--detector` too |
| `tx-dc` | `phy_txdc_cal_init(&phy_param + 0xa8, 0xf, 0, 0)`, after the registration | `tx_dc`, Wi-Fi's graph, a place before its calibration | as `registration` |
| `track-rfpll`, `track-wifi-i2c`, `track-tx-power`, `track-calibration` | `phy_rfpll_cap_track_new`, `phy_tx_i2c_track`, `phy_wifi_track_tx_power_new`, `phy_cal_param_track`, each with the arguments `phy_param_track_tot` gives it, after the registration | `rfpll`, `tracking::i2c::track`, `tx_power`, `calibration`, each decided by the vendor's thresholds at the state's temperature | as `registration` |
| `track-rfpll-forced` | `phy_track_temp_debug(1, 0)`, then `phy_rfpll_cap_track_new` with `phy_param_track_tot`'s argument, after the registration: the RFPLL's threshold zero, the correction due | `rfpll`, told to run | as `registration` |
| `track-calibration-forced` | `phy_track_temp_debug(2, 0)`, then `phy_cal_param_track` with `phy_param_track_tot`'s arguments, after the registration: the calibration's threshold zero, both its branches due | `calibration`, both branches told to run | as `registration`, `--detector` too |

The power detector reads a parabola only where the TX DC search through it is compared (`registration`, `pass-forced`, `track-calibration-forced`); every other comparison takes it quiet, every sample zero.

`track-rfpll` and `track-calibration` make no access on either side: each
child returns at its entry when the temperature has moved less than its
threshold since its last correction (`phy_rfpll_cap_track_new`: under 15
from `phy_param + 0x130`; `phy_cal_param_track`: under 30 from
`phy_param + 0x190`; Blobray `function-records`). Right after the
registration the move is zero, so these two compare the entry's
condition alone. Their `-forced` rows set the threshold to zero, as
`pass-forced` does for the pass, and compare the branch.

A second entry (`close` and the rows after it) runs in the machine the
registration left (`journal-run`'s `run_after`): the same memory, the same
journal, its models keeping what the registration wrote. Ours runs our
registration and then our procedure on one journal and one `PhyState`.
Each side's view holds what it made after its registration. The vendor's
arguments are its own callers' (the source at each, `after.rs`): a
constant, the address of a data object of the image plus an offset, or a
byte of one as the registration left it. Our grant protect is a port that
keeps its edges. In the pinned `libphy.a`, `phy_acquire_grant_protect`
and `phy_release_grant_protect` are weak stubs (`phy_track.o`); the
global ones, which write the coexistence block, are `libcoexist.a`'s
(`coexist_api.o`). The run links only `libphy.a` over the ROM, so the
stubs run: a whole vendor image writes the coexistence block there, the
run does not.

`pass-forced`'s and `track-calibration-forced`'s reports also split the entry by procedure. The vendor's
run marks each call `phy_cal_param_track` makes (`Calls::marked`), and
where the two sides' writes are the same in order and value up to a
procedure's start, that start carries onto our record by the number of
writes before it. Each entry is the procedure of the write after it (a
read before a write is its procedure's; what follows a procedure's last
write is the next one's), so the split is exact on writes and close on
the rest. Each procedure prints each side's writes, reads, our polls
(`Mark::Polled`, each a measurement our counter waits for),
each side's reads of the words our side polls anywhere in the entry (the
vendor's measurements, where the models answer ready at the first read),
the waits and samples the view places, and the holds by length with their
sum. The writes inside a span of kind "same result" are not compared and
carry no start: the span is compared by its state at its end, and its
writes are tallied in the procedure of the first compared write after it.
Writes that part before a procedure's start leave the split out; the
report then names the write, the procedure the vendor's call began there,
and each side's writes around it (`report::AROUND` before and after), each
by its record entry, the vendor's in their functions.

`registration` gives `init_data` (ESP-IDF's default table), a zeroed
`cal_data` and `cal_mode` `PHY_RF_CAL_FULL`. Three of its waits have no
bound the models can end, and the models answer each as the hardware
reads once ready:

| Wait | The vendor's end | The answer | It rests on |
| --- | --- | --- | --- |
| The analog supply's SDM sample (`phy_wait_i2c_sdm_stable`) | the sample reads `0x5b`, or the MAC's microsecond counter moves 9 999 µs, which no model moves | the sample reads `PHY_I2C_SDM_STABLE_VALUE` | the PHY crate's constant (rev0 ROM's comparison) |
| The RFPLL charge pump's lock (`phy_rfpll_chgp_cal`) | the lock status reads set, or 100 reads 20 µs apart, then a print | the status reads locked, its other bits as written | the PHY crate's `rfpll_charge_pump` (rev0 ROM) and the register model's field |
| The frequency synthesizer's software start (`phy_set_chan_freq_sw_start`) | the frequency-ready field reads ready, no bound | ready at the first read after each start | the HAL's `FrequencySynthesizer` (`FrequencyReadiness::After(0)`) |

`phy_get_mac_addr` reads the station's MAC address from the eFuse block,
a per-chip value: the run reads zero, a block never programmed, and
compares nothing that follows from it.

Its report, and each second entry's, names both ends (what ours returned
or its failure; the vendor's return, or the function it stopped in, the
address it read and what that address is: a table's offset, a name
outside the library and the ROM, or nothing the run was given), each
side's counts (accesses, places of time, waits' samples) and both planes.
Its exit code is a comparison's.

A comparison opens its own procedure in the PHY crate (`pub`, re-exported at
the crate's root), whose argument `&mut impl SharedPhyContext` only the
holder of the PHY's state right, or the HAL's journal, is lent.
