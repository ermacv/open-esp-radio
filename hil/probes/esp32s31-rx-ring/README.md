# The receive ring on the stand

`oer-hil-probes-esp32s31-rx-ring` runs the HAL's receive ring
(`radio::ieee80211::dma::receive`) on the product's path, from the root's
claim, over the radio domain it holds (`tasks/277`, `281`). The bring-up and
the ring's start and stop are the path table's, in `src/radio.rs` of the
sender (`esp32s31-case-c-sender`), which this probe includes.

The ring:
- 16 descriptors, in an arena of 32 buffers of 256 octets with the
  64-octet header below the floor;
- the other 16 buffers are the spares a single is lent for;
- case C's 700- and 1 500-octet frames are chains of 3 and 7 descriptors.

Built with the feature `small-ring`, the ring is 6 descriptors (the
walker's list five of them, one held; the other 26 buffers are spares), for
the scenario's cases of a chain over the whole list: the sender's broadcast
of 1 150 octets spans the five.

Built with the feature `buffers-1664`, the ring is 32 descriptors of 1 664
octets, one ordinary MPDU a buffer, with 24 spares. With `ht40` the channel
is 9 and 13 at 40 MHz, the primary 9, as the sender's built with its own.

Built with the feature `restore-fields`, the receiver reads the fields
the PHY's calibrations change and write back (the RX DCO control, TX-DC PWDET's two fields and the
first tone path's control) at each point of its boot, through the HAL's
read-only observers (`radio::phy::rx_dco::observe_control`,
`radio::phy::baseband::observe_tx_dc_pwdet`,
`radio::phy::baseband::observe_tone_path_0_control`), and writes none of
them (`src/restore.rs`). The points: the boot's, once the radio is split;
in each bring-up, before the registration, after it, after the channel,
and after one tracking pass at threshold zero run after the channel (its
common and transmit branches due; whether the common branch committed is
kept); after each take-down. At rest (the boot's point, before a
registration, after a take-down) `MODEM_CONF` is read first through the
probe's claim of the modem's clock word: with the modem's APB clock off or
its reset held nothing is opened or read (`DomainOff`); otherwise a closed
bus clock (`MODEM_CTRL0.REG_MODEM_CLK_EN`) is opened for the read alone and
closed right after, the one word written. With RF open the bus is read as
the HAL's power observation finds it, never opened. Built without the
feature, the bring-up observes nothing and `restore-fields` is refused
(`NotBuilt`).

A frame is the sender's when it is to the station, from the sender the host
named (`expect`), with Frame Control one of the cases'. It is then checked:
- every byte the sender sets agrees (Duration, Sequence Control and Retry
  are the MAC's);
- its length agrees with its case's: the bytes after the header are the
  MPDU without its FCS, rounded up to a word (`HW_RX_CHAIN_LAPS_20261117`).

The probe speaks the HIL protocol (`console = "hil"`): its console serves
the agent (`hil/agent`) and the receiver's requests
(`oer-hil-services-radio-pair`), each answered by what its hardware did.
The cases, their thresholds and the verdict are
[`hil/scenarios/radio-pair`](../../scenarios/radio-pair/README.md)'s.

| Request | What the probe does |
|---|---|
| `snapshot-cold` | before the bring-up: the reset cause, as the adoption read it, the radio domain's power, clock and reset words (`RadioDomain::observe_power`: PMU, HP_SYS_CLKRST, and MODEM_SYSCON and MODEM_LPCON when the modem register bus reads open, unreadable otherwise), the console's words as the HAL's `UsbPads::received` reads them (`USB_DEVICE.CONF0`, `HP_SYS_CLKRST.USB_DEVICE_CTRL0`, `CNNT_SYS.SYS_HP_USB_DEVICE_CTRL`), and hart 0's debugger bit as the executor's idle reads it |
| `bring-up` | the PHY's registration, then Wi-Fi on over it (its power and clocks, one guard: `WifiOff::on`), the tracking due, the channel, the MAC's cold start on the ring; then it reads its snapshot after the bring-up |
| `snapshot-up` | the cold snapshot's words read again after the bring-up, the temperature code, the RF PLL's frequency block and the PHY's calibration results |
| `receive-counters` | the MAC's receive counters, the walker's standing and every descriptor's control word, raw and as its fields read (armed, done with its `LENGTH`, other), the ring's state asked of the keeper and its one answer awaited; refused after a failed turn, whose way out switched the radio off |
| `expect` | the sender's address: a unit is the sender's when it is to the station from that address, never learned from a first frame |
| `agreement` | the MAC's receive BlockAck entry zero of the sender's station: opened for a TID, a start and a window, or closed. Answers the entry as the registers hold it, after the opening or before the removal: its TID and window, the start loaded, the scoreboard's current start and its bitmap |
| `window` | takes the keeper's units for the given time: every single rebound for a spare and every chain joined into a long place, each checked as it comes down, its buffer or place sent back up and the keeper pended; with chains recorded, each case's chains and those whose bytes or length were not the case's; each round the keeper's indication counted; and the MAC handler's: each round what its latch holds taken and counted by cause, the first fatal word it kept, and at the end its entries and its longest run in cycles, since the last window's end. The spares are those up the keeper's queue at its end |
| `marks` | a page of the last window's marks: those the sender's Probe Requests carry, in the order the ring gave them |
| `stall` | withholds the spares from the keeper for the given time (no window takes its units or gives its spares back), so that the ring fills, then asks the keeper where the walker stands |
| `hand-over` | nothing: the radio's owner reads the hart's cycle counter before it hands the command and after it has the answer, the radio level's task when it took the command and when it answers; the answer carries the three spans, `down`, `held` and `up` |
| `turn` | a window, the stop (the walker's edge, the stop request and its hold, the reset after a stop, the release), the cold start, a window |
| `take-down` | the ring's stop, Wi-Fi's level ended (its clocks, then its power), then the PHY's guard ended as the request's kind asks: let go with RF open; closed, then let go; or let go, then a registration let go after a given number of polls. The answer is the domain's record of the last take-down (the close's analog control and the Bluetooth restore, each made, missed or not needed), the drop's cycles, the polls and whether the operation ended by itself; afterwards the power words read then are given (the modem's words read with the bus clock the probe opens for that reading alone and closes again, by its own claim of `HP_SYS_CLKRST.MODEM_CTRL0`, since the last release leaves it off) (`power-words`, `taken-down`) and the next `bring-up` registers the PHY again in the same boot |
| `warm-reset` | with the radio up, answers, then resets the chip by the fatal path's software reset or, for the watchdog's kind, keeps the radio level's task on the CPU so that the feeding task below it never runs and the armed watchdog expires |
| `stop` | the ring's stop, Wi-Fi's level ended, the PHY taken down, the sensor off; afterwards every step but the cold snapshot is refused until the next boot |
| `level-wait` | before the bring-up: the radio level's task waits on its timer as asked, each wait read on both clocks, with hart 0's idle account (`cpu-load`, which the probe's manifest declares) over the request |
| `restore-fields` | the boot's table of the written-back fields (above): each point in its order, its start and what it read; with the feature only, in every state but after the stop |
| `move` | with the ring up: the MAC asked to stop and idle (`run::RunUp::quiet`, its queues' idle rights the proof that no chain is out), the PHY tuned to channel 1 and home, the MAC released; the cycles to idle and the time between | 
| `turn` with a turn of power | the turn's stop and RF's close end one body of Wi-Fi's level, whose end switches Wi-Fi off; the words are read; the next body wakes RF, starts the ring and answers |
| `reset-words` | the words of the MAC's block the vendor's `hal_deinit` writes and our stop leaves to the reset, read after the block's first reset, before the last turn's stop and after its reset |
| `level-restart` | at rest (before a bring-up, or after a take-down): the radio level's task answers the end, reunites the radio and returns its start whole, the ring's parts with it (the composition claims them once; the descriptor table holds its descriptors exclusively, so the parts cross to the task by their type); the owner retires its line and starts it again, and answers the task's polls. With the radio up it is refused (`AlreadyUp`) |

A step that fails answers its phase and index; the probe then refuses
every step but the snapshots, the counters and the stop (`StepFailed`)
until the next boot. The stop takes the hardware down as after a pass; a
turn that failed after its own stop has left the radio stopped, and the
stop is then refused as `Down`. A bring-up that fails leaves only the cold
snapshot.

The ring is served by the receive port's keeper
(`oer-soc-espressif-esp32s31-drivers-radio-ieee80211-port`), the level task of line 20,
P3, between the MAC handler and the radio task: the port's start enables
the walker and the MAC's receive, starts the keeper with the ring and
publishes the station mask; its stop masks the bank, orders the keeper to
stop and awaits its end, which gives the ring, the walker's edge and the
keeper's record (answered with the stop and the take-down). The spares
and the two long places stay up the keeper's queues across its runs.

The MAC bank's events (its raw, status and clear words) are bound to their
handler on line 19, P4, beside TIMG0 T0's; its enable word is the radio
task's, held as the port's guard, with the bound handler as the authority
of its enables. The handler samples RAW and STATUS, raises what they hold in a
latch, and acknowledges the sample; a fatal assertion's RAW word is kept
(the first until the window takes it) and the RAW sample acknowledged after
it. Whether an acknowledged fatal cause rises again at once is not
established. The handler pends the keeper for a receive; the window
takes the latch each round. The power bank stays masked and is bound to no line.

The radio work is the radio level's one task (a level task on line 17, P2,
its timer TIMG0 T0 on line 18, P4), private to the radio's owner, which runs on the application
level: an object the HIL console calls. What observes (the cold snapshot,
read at the composition) answers at once, also while a command works;
each command the owner hands to the radio level's task through the radio's hand-over (`src/radio.rs` of the
sender, shared by path) and answers with its result. Nothing of the HIL
agent is named on level 2 but the service's request and answer types as
data: the radio level's task refuses what it cannot do in its state by its
result, and the owner relays that answer.
