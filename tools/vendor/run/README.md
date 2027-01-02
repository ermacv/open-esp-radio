# Vendor run

The runs of a vendor's functions against our procedures. `cargo vendor-run
<comparison>` runs a vendor procedure from its pinned bytes and our
procedure that follows it, each over the same device models on a journal
of its own (`oer-portable-machine-model`, the chip's models in
`soc/espressif/esp32s31/testing/models`, the PHY and Wi-Fi over the journal by the `hooked` of their
packages), and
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
| The pinned `libphy.a` (from `registration`), linked over the ROM by the pinned toolchain's `rust-lld` with a script this tool writes from the ROM ELF's symbol table: the ROM's global names at their addresses (a library's outside name binds to a global, never to a file's static), bound as [the vendor's firmware binds them](#names-as-the-firmware-binds-them), the three names neither defines (`phy_printf`, `sprintf`, `rtc_clk_xtal_freq_get`) at addresses no segment holds, the last answered, the library's sections from the internal SRAM's origin, ESP-IDF's `.iram1` and `.dram1` beside the toolchain's, the comments, unwind tables, the GNU property note and the RISC-V attributes (`rust-lld` makes one of each itself, `<internal>`) discarded; a global the ROM gives two addresses, or one a script cannot hold, refuses the link, and so does any section the script does not place; each run links in a directory of its own and moves the finished script and image to `target/vendor-run/`, so runs may go at the same time | `journal-run`'s `link`; the names and families this crate's |
| The ROM laid out as the evaluator's memory, by sections: code, constants, its RAM (each `.data` section's bytes, the rest zero), and the tool's 64 KiB stack below the ROM's RAM, all within the chip facts' internal SRAM, the ROM's `.stack*` as RAM; the linked library laid out the same way beside it | `journal-run`'s `image` |
| The vendor's function run: entry by symbol, `ra` the sentinel, `sp` and `s0`–`s11` given named values and checked after the return; every other register unset | `oer-analysis-riscv-execute`, `Runs::base().with(M).with(C)` |
| The vendor's bus: an address a journal memory holds is its access (`JournalLog::block_at`); a half-word is refused; a call to the ROM's `ets_delay_us(n)` is taken as a hold; a call to an answered name returns its answer in `a0` (`rtc_clk_xtal_freq_get`: the crystal's frequency in MHz, from the register model's `XTAL`) | `journal-run`'s `run`; the names and the answer this crate's |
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
  counted, their count is one entry, and the last of them is recorded behind it. `ets_delay_us(n)` moves the time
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
- Ours: the end of a poll that no settle bounds asks nothing. Its tries are
  transactions with waits of their own, compared as any other, and the holds
  between them are holds; the vendor's loop shows the same.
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
  block of the pair's that holds nothing yet. Each pair says, with its `SOURCE:`, which
  fields of that block its function reads, and that it writes them first: one that
  it reads and has not written stops the run there.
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
  They follow the side's other steps. A structure holds what the pair states of it, and
  the vendor's run stops at an octet that nobody stated. One that the function reads and that decides
  nothing is stated as `unused`, a pattern that nobody writes; one that decides something, zero
  too, as what it is.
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
- **A stated difference is seen.** A pair that states differences and whose vendor's steps are the expectation in
  every case has none left: the vendor does by himself what ours was to do in his place, as behind a new library. The
  pair parts, with all its cases, and says so. No pair is excepted. A difference that no case shows gets its case or
  loses its statement. Where the expectation says steps of ours's own (`Step::Own`), the vendor's are never it: such a
  pair is not told so.
- **A step of the vendor's that ours leaves out is named whole** (`pairs::left_out`): its place, whether it is read or
  written, which bits a write clears and which it sets, in the vendor's order, each as often as it comes. A read's value
  is the hardware's and is no part of the name. A named step that the vendor makes no more stands in the expectation
  (`Step::Lacks`), and another one in its place or one more stays there, so the pair parts.
- **Steps of ours's own** (`Step::Own`): where the departure is another way to the
  same result, the expectation says so for the steps that differ, and says
  behind it what they leave (`Step::Ends`): each word and each analog register by
  its last value, those that the vendor's steps leave and no other, but for a
  place that the steps behind them write again. How many steps ours makes there
  and what it asks of time are its own. They end where the expectation's next
  steps follow. A word that the hardware writes and neither side does is said by its last read (`End::Found`): the
  bounds of what it finds and the bits that are the vendor's. A whole run's state admits such a word where it holds
  at each side's end what that side read there last, and tells it; one that changed since is compared as any other.

A case holds only where both sides ended well: ours without a failure, the
vendor's returned with its callee-saved registers as given. Otherwise it is
`STOPPED`, whatever its steps, and counts as one that parts. A name the pair
answers, a pointer or an object that the image lacks refuses the pair.

`cargo vendor-run pair [NAME]` runs one pair or every pair: per case,
whether ours is the expectation, and where not, the vendor's steps, ours
and the expectation. Exit 0 where every case holds, 1 where one does not, 2
where a pair is refused or the tool could not run.

**One run at a time.** Each run links the vendor's library into one directory of the checkout
(`target/vendor-run`), so two at once take the image from under each other: they are run one behind
another.

| Pair | Vendor | Ours | Stated differences |
| --- | --- | --- | --- |
| `tsens-temp-read` | the ROM's `phy_tsens_temp_read` | `observe_temperature_with_hal` | a DAC outside the table ends the read with a fault, where the vendor reads past its table; that of a tracking pass stands before the pass and not at its end |
| `open-i2c-xpd` | the library's `phy_open_i2c_xpd_new` | `open_i2c_xpd` and `known_values` behind it, `open_i2c_power` | the I2C tie's release writes nothing and its set reads nothing; the SAR I2C's power is the sensor's; the SDM poll counts its samples and holds 20 µs behind each; a registration writes the eight fields that a failed one can leave on or out |
| `open-i2c-xpd-reset-released` | the same, the power alone | the same | the same, from a SAR whose reset is released: that the vendor holds it shows here |
| `dis-hw-set-freq` | the library's `phy_dis_hw_set_freq_new` | `disable_hardware_frequency` | the MAC's microsecond counter is not read |
| `xpd-rf` | the library's `phy_xpd_rf_new`, which its close makes | `power_off_rf` | the word of the immediate clock ties is not read before its store |
| `iq-est-enable` | the ROM's `phy_iq_est_enable` | `start_estimate` | a microsecond is held behind each sample that is not ready |
| `synthesizer-ready` | the ROM's `phy_wait_freq_set_busy` | `await_frequency` | the wait has an end, and a microsecond is held between its samples |
| `synthesizer-switch` | the ROM's `phy_set_chan_freq_sw_start` | `switch_synthesizer` | the same, in its own wait |
| `tone-sar` | the ROM's `phy_pwdet_tone_start` | `start_conversion` | the same, of the power detector's converter |
| `pwdet-code-cal` | the ROM's `phy_pwdet_code_cal` | `pwdet` | the same, of each of its conversions |
| `frequency-table` | the library's `phy_set_chan_freq_hw_init(2, 4)`, which its registration makes | `channel_frequency_init` | the parameters of the frequency's memory are not read back from their registers, 95 reads: ours has them as constants |
| `pbus-memory` | the ROM's `phy_set_pbus_mem` | `pbus_memory` | the six words of the groups' bounds are not read back to be kept for a wake: ours has them as a constant |
| `tx-iq` | the ROM's `phy_rfcal_txiq` in its two forms | `tx_iq_calibration` | the tone's word is not read ahead of the measurement; the end takes back the arm, the mode and the polarity, where the vendor stores the word that it read |
| `mac-address` | the ROM's `phy_get_mac_addr` | nothing | the station's address is not read: ours keeps no calibration's data to mark with it |
| `tsens-read-init` | the library's `phy_tsens_read_init` | `TemperatureSensor::power_on` | `phy_set_tsens_power` is ESP-IDF's override, from its source; the override's range write is the reading's; the readout is not opened before the power-on, by the owner's word; in a registration it stands before it |
| `tsens-power` | the library's `phy_set_tsens_power(1)`, which its wake calls | `TemperatureSensor::power_on` | it is ESP-IDF's override, from its source; the override's range write is the reading's; in a wake it stands before it |
| `txdc-pwdet` | `phy_txdc_cal_pwdet_init`, every call it makes answered | `TxDcPwdetFields` within, the SAR's mode between | the two fields not read at the entry; the exit writes 0x64 and 0x50 in place of the read ones |
| `ampdu-delimiters` | the ROM's `ppProcTxSecFrame`, the count of an HT subframe's empty delimiters | the port's `TxFree::link_aggregate` | the minimum is what the aggregate's rate sends in the spacing; the count is rounded up |
| `he-ampdu-length` | the ROM's `rx11AXRate2AMPDULimit`, its table for a TXOP of zero, the thirty entries | `PhyRate::max_psdu_within` of the rate's `max_txtime` | the PPDU lasts up to the PHY's 5.484 ms, not 3.5 ms |
| `he-smpdu-length` | `libpp`'s `ppCalTxHESMPDULength`, MPDUs of twelve lengths, each remainder by four of three | `MacHeApepLength::of_smpdu` | the padding of the subframe is not counted: the MAC puts it in |
| `he-leave` | libpp's `hal_he_set_bss_color`, the last call of a leave | `Mac::clear_he_association` | the match of the BSSID and the bitmap of the colors go in the same operation; both color enables are set, and the identifier and all that an association wrote are as the start leaves them, and no padding is written; the MAC is told of no set of BSSIDs any more |
| `he-co-hosted` | libpp's `hal_he_set_co_hosted_bss`, a network that announces no co-hosted set and one of each exponent, 0 to 8 | `Mac::set_co_hosted_bss` | whether there is a set of BSSIDs is not asked of the MAC; nothing is read back for a log |
| `bssid-set` | libpp's `hal_he_set_multi_bssid`, sets of each size with the network that sends the beacon and with others | `Mac::join_bssid_set` | the receive walker's word is not written |
| `he-packet-padding` | libpp's `hal_he_set_packet_padding_us`, the three numbers that a peer asks for | `Mac::set_he_packet_padding` | the padding is the longest, whatever the peer asks for: one word serves every peer, and the MAC's start writes it |
| `sounding-report` | libpp's `trc_set_bf_report_rate` with its two leaves, by the metric that `rcUpSched` and `rcLowerSched` make of fourteen links | the rate policy's `sounding_report`, then `Mac::set_beamforming_report_rate` | the metric is the ratio of the peer's answers, the noise floor not taken from it; a peer without OFDM at 6 Mb/s gets the lowest index in its place |
| `trigger-queue` | `mac_tx_set_tb` over chains laid as memory: each queue, the four limits, one frame to sixty-four, frames alike and unlike | `Mac::prepare_he_trigger_based_queue` | the octets that wait are the sum of the frames', not the first's once for each |
| `he-rts-threshold` | libpp's `ic_set_he_rts_threshold_bytes_tab`, then the ROM's `ic_get_he_rts_threshold_bytes` over its table: nine thresholds with each HE-MCS, the guard intervals and the paddings in turn | `cost::longest_below` | the answer has its signal extension; an exchange exactly as long as the threshold is protected; the packet extension is the longest; no result is kept in a half-word |
| `txdc-search` | the library's `phy_txdc_cal_pwdet_new`, over a detector that reads zero and over a parabola | `tx_dc_pwdet_search` | the least is found by a parabola's fit, its steps ours's own; the four codes found are forced as the vendor forces them |
| `crystal-duty` | the library's `phy_xtal_duty_cal_init`, over the duty of a power cycle and over one that a calibration chose | `crystal_duty` | the duty that stands there is not read; every search begins at 63, a power cycle's |
| `dco-xtal-duty` | `phy_xtal_duty_cal`, every call it makes answered | `ControlCleared` within | the RX DCO's control field is not read before it is cleared; it is left at zero in place of the read value |
| `dco-rx-gain-table` | `phy_set_rx_gain_table`, the same | the same, the AGC's two limits behind it | the same |
| `rx-gain-heard` | the library's `phy_set_rx_gain_table`, whole, over a quiet channel and a busy one | `rx_gain_unless_busy`, told to keep the codes | ours listens before the first search; a busy channel ends it there; the RX DCO's control as in `dco-rx-gain-table` |
| `dco-one-step` | `phy_pbus_rx_dco_cal_1step_new`, the same | `ControlCleared` within | the same |
| `dco-whole` | the ROM's `phy_pbus_rx_dco_cal`, the same | `ControlCleared` within | the same |
| `bt-tx-pwctrl` | `phy_bt_tx_pwctrl_init`, the TX power's search and its index answered | `BluetoothTxPowerLevel` within, its paths and DC codes between | the control's two bytes not read at the entry; the exit writes the registration's byte in place of the read ones |
| `mac-interrupt` | the ROM's `wDev_ProcessFiq` over a bank whose causes stand until they are cleared: each cause alone and two together, one that rises again and another that rises behind the clear, and none; what serves a cause answered | the driver's `mac_entry` | nothing but the first bank is asked, and nothing else is cleared; another cause behind the clear is left for an entry of its own; a fatal assertion has the RAW word read beside it, and ends the entry; an entry ends behind three looks at a cause that stands |
| `mac-quiet` | libpp's `hal_mac_deinit`, no target wake time running (answered); a MAC idle at once, and one busy by each of the activity's three bits | the unit's `Open::quiet` | the activity is not read before the request; the poll of the activity has a bound; a busy activity is read once before that poll |
| `chain-started` | libpp's `lmacTxFrame`, the start of a queue's chain whole, over the frames of `mac-tx-program` | `TxQueues::start_chain_tx` | `mac-tx-program`'s; both of software's requests, RTS and CTS, are written in one change right before the start, for a frame without protection too; the MAC's time is not read |
| `chain-taken-back` | libpp's `lmacStopTransmit` over a queue that waits | `TxQueues::take_back_tx` | VALID is asked first; an edge and a collision that rose meanwhile are cleared |
| `chain-on-air` | the same over a queue whose chain the MAC has | the same | nothing is written over a chain that is on the air |
| `single-ended` | libpp's `lmacProcessTxComplete` over a frame alone that its ACK answered, the frame's way on answered | `TxQueues::tx_ends`, `TxQueues::take_tx_completion` | the collisions and the timeouts are read with the completions; a word is read once, and one whose value nothing takes is not |
| `aggregate-ended` | the same over an aggregate that a BlockAck answered | the same with `TxQueues::take_block_ack_completion` | the same, and the BlockAck is read before the completion is acknowledged, with whether it came |
| `tx-error` | the ROM's `lmacProcessTxError`, each of the 256 details of a transmission's error, the ends' handlers answered by their numbers | the driver's `transmit::read` | a frame that the stop cut is told as cut, not as a collision; a frame refused before the air is an anomaly, not an ACK timeout |
| `rts-error` | the ROM's `lmacProcessTxRtsError`, the same of an RTS's error | the same | an error without a name ends the chain unsent, where the vendor gives it no end |
| `mac-start` | libpp's `hal_init`, the operating system's table given | `ResetMac::begin_cold_start`, `StartingMac::look`, `ReadyMac::configure`, `PreparedMac::open` | the walker is off first; the core is held; the first bank opens last and for the causes with a handler alone, the second stays closed; the receive buffers' words and two shared words are their owners', and of the first the MAC's two limits hold the image's DMA memory, where the vendor's hold the whole SRAM; the powers are written behind the preparation, before the core opens; reads nothing takes are left out; the interface addresses follow and both contexts are closed; the wait for the ready edge has a bound; the last receive buffer is kept for four of the vendor's six rules, at the first four places; the packet padding of HE is the start's, the longest |
| `move-powers` | libpp's `hal_init_tx_pwr`, the PHY's power of a rate given | `OpenMac::set_powers`, then `OpenMac::resume` | the MAC is let go behind its powers, where the vendor lets it go before them |
| `mac-stop` | libpp's `hal_deinit` | the halt's close of the MAC's two banks and the key table's erasure | four words are left to the block's reset, which ends every stop of ours; the bank's part is not cleared before the whole; the causes are cleared behind the mask, by a sample; the second bank is closed; the key table is erased |
| `ring-published` | libpp's `mac_rxbuf_init`, its pointer to the first descriptor given | `RxRing::publish_cold` | the MAC's two limits are round the image's DMA memory, where the vendor's are round the whole SRAM |
| `foreign-words` | what libpp's `hal_init` does to the words of the MAC's block that its reset clears and others own, and its discarded read of the baseband's; one case a width of the channel | `WifiOn::first_reset`, behind the pulse | the channel's nibble is written first, behind each reset |
| `mac-tx-program` | libpp's `hal_mac_tx_set_ppdu`, a frame's structures given: a non-HT PPDU answered by an ACK, by a BlockAck and by nothing; an HT and an HE A-MPDU, HE's with the stack's unwritten octets zeros and ones; an HT MPDU alone, with an RTS asked for and without; an HE one alone under software's HE Control, and without it for a traffic identifier that the vendor arms for a Trigger and for one that it does not | the unit's `TxQueues::program_ppdu` | the BSS color is the program's, not read back; nothing is armed for a Trigger; an RTS is asked for after the contention's words |
| `mac-tx-program-trigger` | the same, of the frame that he arms for a Trigger | the same | the same, from words in which neither the timer's enable nor the queue's validity stands |
| `beacon-queue` | the same, a beacon's frame given for voice's queue, the vendor's for the TID 7 | the same, given for queue four | a beacon goes on queue four, not on voice's |
| `rx-agreement-added` | libpp's `hal_agreement_add_rx_ba`, a station's agreement in each of the eight entries | `writes::add_agreement` | every store follows a read of its word; nothing is read back for a log; the MAC counts the TID, behind the entry |
| `rx-agreement-ended` | libpp's `hal_agreement_del_rx_ba`, a station's agreement taken out of an entry | `writes::end_agreement` | the MAC counts the TID no more, before the entry goes; every store follows a read of its word; nothing is read for a log |
| `rx-agreement-moved` | libpp's `hal_agreement_clr_rx_ba`, a running agreement moved to another window | `writes::end_agreement`, then `writes::add_agreement` | the agreement is ended and added again, each word of its entry left as the vendor leaves it; every store follows a read of its word; the MAC does not count the TID between the two |
| `second-bank-added` | libpp's `hal_agreement_add_extra_softap_rx_ba`, an access point's agreement in each of the eight entries | `writes::add_agreement` | every store follows a read of its word |
| `second-bank-ended` | libpp's `hal_agreement_del_extra_softap_rx_ba`, its end | `writes::end_agreement` | the same |
| `key-installed` | libpp's `wDev_Insert_KeyEntry`, a CCMP key of each kind in the entries that the port gives it | `LinkWrites::install_pairwise`, `LinkWrites::install_group` | the entry's ten words are zeroed first; the entry is valid once its key is whole; a group's key lies in the entry of its place, not of its Key ID |
| `key-end` | libpp's `hal_crypto_clr_key_entry` | `LinkWrites::remove_key` of an interface's last key, its reception off | the MAC's local time is read behind the entry, by which a frame that began under the key is told; the interface's cipher word is the cold start's again |
| `interface-end` | libpp's `hal_crypto_clr_key_entry`, then `ic_set_rx_policy` of the access point: the last key and the rule in the order of `wifi_softap_stop`, which is read and not run | `LinkWrites::end_receive`, then `LinkWrites::remove_key` | the receive rule ends first, and the keys behind it; the BSSID's words are zeros behind its closed match; a key's end is `key-end`'s |
| `scan-rule` | libpp's `ic_set_rx_policy`, then `ic_set_rx_policy_ubssid_check`: a station's rule in a scan in the order of `wifi_set_rx_policy`, case three, which is read and not run; a station without a network, and one of a network | `LinkWrites::change_receive` | the BSSID of a station's network is published before its scan |
| `access-point-rule` | libpp's `ic_set_bssid`, then `ic_set_rx_policy`: an access point's rule in the order of `wifi_set_rx_policy`, case eight, which is read and not run; one that asks for sealed frames without a key, and one that does not | `LinkWrites::change_receive` | the address, by `ic_set_mac`, goes first and is not run here; what becomes of a sealed frame without a key is said behind the rule |
| `station-rule-end` | libpp's `ic_set_rx_policy`, then `ic_set_rx_policy_ubssid_check`, of the station: its rule's end in the order of `wifi_set_rx_policy`, case two, which is read and not run | `LinkWrites::end_receive` | the BSSID's words are zeros behind its closed match |
| `tx-priorities` | libpp's `hal_set_tx_pti`, on the first queue and the last | `Open::set_tx_pti` | none |
| `beacon-priorities` | libpp's `hal_set_rx_beacon_pti` | `WifiWords::set_rx_beacon_pti` | none |
| `beacon-time` | libpp's `hal_set_rx_beacon_time` | `WifiWords::set_rx_beacon_time` | none |
| `beacon-priorities-cleared` | libpp's `hal_clear_rx_beacon_pti` | `WifiWords::clear_rx_beacon_pti` | none |
| `interface-edca` | libpp's `hal_mac_tx_config_edca`, the queue's one set as a station's join leaves it, for a station's frame and for an access point's | `TxQueues::configure_edca` | an access point's frame contends by its own set, not by the station's |
| `systimer-target` | the ROM's `systimer_hal_set_alarm_target`, its conversion of a time given as the identity | the unit's `Target0`, its `AlarmTarget::load` | the comparator is not switched off around its load; the target's words are read, and their bits without a field kept |
| `rate-evaluated` | `rcUpdateRate` over a controller laid as memory, an HE link's, in twenty-one states | the rate policy's `RateControlState::evaluate` | it is evaluated as an exchange ends, not as the next frame is picked; an SNR below zero gives nothing of the share back; each peer counts its own evaluations |
| `rate-good` | `TRC_PER_IS_GOOD`, on both sides of each of its edges | the rate policy's `is_good` | an SNR below zero gives nothing of the share back |
| `rate-highest` | `rcGet11AXHighestRateIdx`, each rate of its table | the record that the rate policy's `StaRateControlAssociation` begins an HE link at | a peer of HE-MCS 0 to 7 begins at the record of HE-MCS 7, not 8 |

The MAC's pairs run in an image of their own: the pinned `libpp.a` linked over
the ROM, the names only other libraries define at address zero, which no
segment holds, so that a run that reached one would stop there. `systimer-target`, a function
of the ROM alone, runs in that image too. `mac-start` runs
the library's `wdev_funcs_init` first, which fills the ROM's table of the MAC's
functions, and so do `mac-tx-program`, `chain-started`, `beacon-queue`, `move-powers`, `single-ended`,
`aggregate-ended`, `tx-error`, `rts-error` and `mac-interrupt`; nothing runs before the others.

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
  first and the compared part, step by step. The vendor's state at its end is taken as it would be with the pair's
  expectation made there: a word or an analog register that the call wrote holds what another step wrote last; where none
  did, what the expectation writes last; and where that writes nothing, what stood at the start.
- A call may lie inside another's (`phy_txdc_cal_pwdet_new` in `phy_txdc_cal_pwdet_init`,
  `phy_pbus_rx_dco_cal_1step_new` in `phy_set_rx_gain_table`). Its pair's expectation is
  taken first, and the other's pair expects over that.
- An expectation over a whole run has that call's steps alone. Where a pair's
  start states a value the run has of its own, the pair says how the steps show
  it (`Expected::Start`); one that needs its case (`Expected::Case`) does
  not stand in a whole run.

## The time plane

A place of time lies after a number of accesses of its side's view, what
the pairs hold gone. Between two blocks of
the plane of every access the sides make the same accesses, one for one:
a place there has its counterpart on the other side, as far from the start
of that run of shared accesses, and the two are compared. A block owns its
places from its first access's to its last's, both borders included: what
each side asked of time in a block that parts is counted with that block
and not compared. The places before the first access and after the last
are compared where no block borders them.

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

`cargo vendor-run all` runs every comparison in each daily world ([The worlds](#the-worlds)) from each start ([The starts](#the-starts)), the channel at
each of its six tunings (the comparisons are the command line's subcommands, so a new one
joins), and every pair, and prints two Markdown tables: each comparison's
exit code, its access blocks, its write blocks, its state parts (the state's
differences: the words and the analog registers either side changed whose
values at the end differ, counted together) and its time's partings (a pbus-clear's cases added); each pair's exit code, its cases, how many part
and its stated differences, counted, so that the list of pairs and what it
lets through is seen. A pair's row in `table.tsv` is named
`pair:<name>`; its report is `pair-<name>.txt`. `--out DIR` writes each comparison's report
(`<comparison>-<world>-<start>.txt`) and the table's rows (`table.tsv`, a line each:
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

## The worlds

What the devices measure, and how long they take, is the comparison's `--world`, the same for both sides.

| World | The measurements |
| --- | --- |
| `still` | each reads zero: every search ends at its range's edge or at once |
| `moving`, the default | the power detector reads a parabola over the forced DCO codes, its least at 261 and 253, within a spacing of the search's start; the estimator's offset is what the codes do not cancel, the first paths' 248 and 263 with the second paths at 256, of either sign, and the halves of its signal have two signs; the TX DC's comparators turn at the codes 262 and 251 |
| `far` | as `moving`, the detector's least at 276 and 239, beyond a spacing: the two sides part there by the decision that the pair `txdc-search` states, so it is no row of the daily table |

In `still` every device is ready at its first read. In the others each takes a time by the run's clock: PBUS and a
host of the analog bus behind each command, the supply behind its power, the charge pump's lock behind its pulse,
the synthesizer behind a switch, the detector and the TX DC's comparators behind a start. The numbers are made up but
for the detector's (`World::takes`), each longer than either side takes to its first look. A wait's samples are not
compared, but that it is a wait, of which word, what it holds between its samples and how it ended. The estimator alone
is counted in reads: the vendor waits for it in a loop of two words, which is no wait in the record and moves no clock
of his run, so its reads stand one by one and each side has to make as many.

A measurement answers by the codes that were forced, and not by how often it was read: a pair may leave out
a read of the vendor's, and a value that moves with the reads would part the sides behind it. The curve's floor
and bend are a board's (`HW_S31_TX_DC_DENSE_SCAN_20261212`), every other number is made up for the comparison.

## The starts

What every word that no model answers holds as a run begins is its `--from`: `zeros` or `ones`, the default, and
the table has each comparison from both. A bit that one side clears and the other keeps shows from ones alone, and one
that it sets from zeros alone.

A pair runs each of its cases from both too (`Pair::starts`). One that cannot has a start of its own and says why;
the table lists these with their reasons. An expectation that needs what a word held is given it
(`Expected::Start`, `Expected::CaseFrom`).

Ones are not in every bit of a whole run (`registration::journal`): the trigger word of the PMU's immediate clock ties reads zero whatever
is written, and four words of the front end begin with the fields at zero that a registration of ours writes and the
vendor keeps, as they are on a board. What ours does with ones there its pairs hold (`open-i2c-xpd`, `dco-*`).

## Comparisons

| Comparison | Vendor | Ours | Models |
| --- | --- | --- | --- |
| `pbus-clear` | `phy_pbus_clear_reg`, complete rev0 ROM | `oer_soc_espressif_esp32s31_drivers_radio_phy::pbus_clear` | `PhyDevices`, both basebands, PBUS idle at its first read and 5 µs after each command |
| `registration` | `register_chipv7_phy`, the pinned `libphy.a` over the ROM | `register_state` | `PhyDevices`, the Wi-Fi baseband enabled, the eFuse block reading zero; the measurements, and how long each device takes, as `--world` says |
| `dcode` | the ROM's `phy_dcode_cal_init`, no argument, after the registration: on the ROM alone it reads the ROM's PHY state pointer, zero before a registration | `dcode`, after `register_state` | as `registration` |
| `close` | `phy_close_rf`, after the registration: its temperature read first | `observe_temperature_with_hal` then `execute_rf_close_with_hal`, as our owner's `close` runs them, after `register_state` | as `registration` |
| `wake` | `phy_wakeup_init`, after the registration and `phy_close_rf` | `execute_rf_wake_with_hal`, after `register_state` and our close | as `registration` |
| `channel` | `phy_chip_set_chan(11, 0)`, after the registration | `channel`, channel 11, bandwidth image 0, the outermost force depth; `--tuning` for 40 MHz, the second channel above or below, for channel 14, and for channels 11 and 14 with channel 14's option on, by which both sides have a branch of their own | as `registration` |
| `pass` | `phy_param_track_tot(1, 0)`, after the registration | `pass`, decided by the vendor's thresholds (RFPLL 15, TX power 10, calibration 30) on our measurement made before the compared part, which the pair `tsens-temp-read` holds there | as `registration` |
| `pass-forced` | `phy_track_temp_debug(2, 0)`, then `phy_param_track_tot(1, 0)`, after the registration: the calibration's threshold zero, both its branches due | `pass`, decided as `pass` with the calibration's two branches told to run | as `registration` |
| `tx-dc` | `phy_txdc_cal_init(&phy_param + 0xa8, 0xf, 0, 0)`, after the registration | `tx_dc`, Wi-Fi's graph, a place before its calibration | as `registration` |
| `track-wifi-i2c`, `track-tx-power` | `phy_tx_i2c_track`, `phy_wifi_track_tx_power_new`, each with the arguments `phy_param_track_tot` gives it, after the registration | `tracking::i2c::track`, `tx_power`, the second decided by the vendor's threshold at the state's temperature | as `registration` |
| `track-rfpll-forced` | `phy_track_temp_debug(1, 0)`, then `phy_rfpll_cap_track_new` with `phy_param_track_tot`'s argument, after the registration: the RFPLL's threshold zero, the correction due | `rfpll`, told to run | as `registration` |
| `track-calibration-forced` | `phy_track_temp_debug(2, 0)`, then `phy_cal_param_track` with `phy_param_track_tot`'s arguments, after the registration: the calibration's threshold zero, both its branches due | `calibration`, both branches told to run | as `registration` |

The RFPLL's and the calibration's children are compared with their thresholds at zero alone. Behind a
registration the temperature has not moved, and each returns at its entry (`phy_rfpll_cap_track_new`: under 15 from
`phy_param + 0x130`; `phy_cal_param_track`: under 30 from `phy_param + 0x190`; Blobray `function-records`), so
neither side would make an access. `pass` compares that both let them be. The threshold is set as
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
sum. The writes that a pair leaves to ours (`Step::Own`) are not compared
and carry no start: the pair compared them by what they leave, and they are
tallied in the procedure of the first compared write after them.
Writes that part before a procedure's start leave the split out; the
report then names the write, the procedure the vendor's call began there,
and each side's writes around it (`report::AROUND` before and after), each
by its record entry, the vendor's in their functions.

`registration` gives `init_data` (ESP-IDF's default table), a zeroed
`cal_data` and `cal_mode` `PHY_RF_CAL_FULL`. Three of its waits have no
bound the models can end, and the models answer each as the hardware
reads once ready, at once or behind the time that the world says:

| Wait | The vendor's end | The answer | It rests on |
| --- | --- | --- | --- |
| The analog supply's SDM sample (`phy_wait_i2c_sdm_stable`) | the sample reads `0x5b`, or the MAC's microsecond counter moves 9 999 µs, which no model moves | the sample reads `0x5b` behind the supply's power | the analog master's model `BehindTheSupply` (rev0 ROM's comparison) |
| The RFPLL charge pump's lock (`phy_rfpll_chgp_cal`) | the lock status reads set, or 100 reads 20 µs apart, then a print | the status reads locked, its other bits as written | the analog master's model `ChargePump` (rev0 ROM) and the register model's field |
| The frequency synthesizer's software start (`phy_set_chan_freq_sw_start`) | the frequency-ready field reads ready, no bound | ready behind each start | the front end's model `FrequencySynthesizer` (`Readiness::After`) |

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
holder of the PHY's state right, or the blocks' journal, is lent.
