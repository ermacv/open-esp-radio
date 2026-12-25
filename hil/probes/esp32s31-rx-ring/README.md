# The receive ring on the stand

`oer-hil-probes-esp32s31-rx-ring` runs the HAL's receive ring
(`radio::ieee80211::dma::receive`) on the product's path, from the root's
claim, over the radio domain it holds. The radio is two
tasks: the radio's session on the application's level (`src/session.rs`), which
owns the PHY and Wi-Fi's power and clocks, and the port on the radio's level
(`src/image.rs`), which owns the MAC while it runs and the ring. The port asks
the session for its MAC, for a channel and for the halted MAC's reset. The port's
start and stop are in `src/radio.rs` of the sender (`esp32s31-case-c-sender`),
which this probe includes. The session is composed of the parts of
`oer-soc-espressif-esp32s31-drivers-radio-session` in its order, with the probe's
readings between them (`src/phy.rs`).

The ring:
- 16 descriptors, in an arena of 32 buffers of 256 octets with a
  frame's header of 64 octets before it;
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
them (`src/restore.rs`, `src/restore/book.rs`). The points: the boot's, once the radio is split;
in each bring-up, before the registration, after it, after the channel,
and after the first tracking pass after the channel, which the host sets at
threshold zero (`set-passes`; its common and transmit branches due; whether
the common branch committed is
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
| `bring-up` | the port asks for its MAC: the session registers the PHY, switches Wi-Fi on over it (its power and clocks, one guard: `WifiOff::on`), runs the tracking pass that is due, resets the MAC's block and lends the MAC; the port prepares it cold, asks for the channel, opens the core and starts the ring. The answer has how long the port waited for each, and what the session read of the PHY |
| `snapshot-up` | the cold snapshot's words read again after the bring-up, the temperature code, the RF PLL's frequency block and the PHY's calibration results |
| `receive-counters` | the MAC's receive counters, the walker's standing and every descriptor's control word, raw and as its fields read (armed, done with its `LENGTH`, other), the ring's state asked of the keeper, which answers before its next service, and its one answer awaited; no ring's state once the keeper serves nothing more, after its walk's anomaly; at rest the ring as the last run left it, read at the stop before the block's reset (`AtRest`), without descriptors where no run was |
| `expect` | the sender's address: a unit is the sender's when it is to the station from that address, never learned from a first frame |
| `agreement` | the MAC's receive BlockAck entry zero of the sender's station: opened for a TID, a start and a window, or closed. Answers the entry as the registers hold it, after the opening or before the removal: its TID and window, the start loaded, the scoreboard's current start and its bitmap |
| `window` | takes the keeper's units for the given time: every single rebound for a spare and every chain joined into a long place, each checked as it comes down, its buffer or place sent back up and the keeper pended; with chains recorded, each case's chains and those whose bytes or length were not the case's; each round the keeper's indication counted; and the MAC handler's: each round what its latch holds taken and counted by cause, the first fatal word it kept, and at the end its entries and its longest run in cycles, since the last window's end. The spares are those up the keeper's queue at its end |
| `marks` | a page of the last window's marks: those the sender's Probe Requests carry, in the order the ring gave them |
| `stall` | withholds the spares from the keeper for the given time (no window takes its units or gives its spares back), so that the ring fills, then asks the keeper where the walker stands; refused (`NotServed`) by a keeper that serves nothing more |
| `hand-over` | nothing: the radio's owner reads the hart's cycle counter before it hands the command and after it has the answer, the radio level's task when it took the command and when it answers; the answer carries the three spans, `down`, `held` and `up` |
| `turn` | a window, the port's stop (the walker's edge, the stop request and its hold, the reset after a stop, the release, the MAC home) and with it Wi-Fi's power off; the next run asked for at once, RF open throughout, or after the session closed RF for want of a user; a window |
| `take-down` | the port's stop, the MAC home, Wi-Fi's level ended (its clocks, then its power), then the PHY's guard ended as the request's kind asks: let go with RF open; closed, then let go; or let go, then a registration let go after a given number of polls. The answer is the domain's record of the last take-down, the drop's cycles, the polls and whether the operation ended by itself; afterwards the power words read then are given (the modem's words read with the bus clock the probe opens for that reading alone and closes again, by its own claim of `HP_SYS_CLKRST.MODEM_CTRL0`, since the last release leaves it off) (`power-words`, `taken-down`) and the next `bring-up` registers the PHY again in the same boot |
| `warm-reset` | with the radio up, answers, then resets the chip by the fatal path's software reset or, for the watchdog's kind, keeps the radio level's task on the CPU so that the feeding task below it never runs and the armed watchdog expires |
| `stop` | the port's stop, the MAC home, Wi-Fi's level ended; then the session gives the radio back: the PHY taken down, the sensor off. The next `bring-up` registers it again |
| `level-wait` | before the bring-up: the radio level's task waits on its timer as asked, each wait read on both clocks, with hart 0's idle account (`cpu-load`, which the probe's manifest declares) over the request |
| `restore-fields` | the boot's table of the written-back fields (above): each point in its order, its start and what it read; with the feature only, in every state but after the stop |
| `move` | with the ring up: the MAC asked to stop and idle (`run::RunUp::quiet`, an opening that gave its queues up, so no chain is out), channel 1 and then home asked of the session, the MAC released; the cycles to idle and the time between |
| `set-passes` | the session's tracking policy: the vendor's, or a pass every so many milliseconds with the calibration's threshold the vendor's or zero, from the next turn of the run on. Answers what the passes since the last request did: how many, how many recalibrated, the longest of each kind and the power detector's conversions |
| `reset-words` | the words of the MAC's block the vendor's `hal_deinit` writes and our stop leaves to the reset, read after the block's first reset, before the last turn's stop and after its reset |
| `level-restart` | at rest (before a bring-up, or after a stop or a take-down): the radio level's task answers the end and returns its start whole, the port's parts, its ends of the link and the ring's parts with it (the composition claims them once; the descriptor table holds its descriptors exclusively, so the parts cross to the task by their type); the owner retires its line and starts it again, and answers the task's polls. With the radio up it is refused (`AlreadyUp`). The session's task is not touched |

A step that fails answers its phase and index. A start or a move that fails, and
a tracking pass that fails in a run, end the run: the port stops, the MAC goes
home, the PHY goes down after it, and the port is at rest until the next
`bring-up`, refusing every other step as `NotUp`.

The ring is served by the receive port's keeper
(`oer-soc-espressif-esp32s31-drivers-radio-ieee80211`), the level task of line 20,
P3, between the MAC handler and the radio task: the port's start enables
the walker and the MAC's receive, starts the keeper with the ring and
publishes the station mask; its stop masks the bank, orders the keeper to
stop and awaits its end, which gives the ring, the walker's edge and the
keeper's record (answered with the stop and the take-down). The spares
and the two long places stay up the keeper's queues across its runs. The question
of the ring's state is the probe's own: its ring wraps the port's and answers it,
with the walker's standing and the descriptors' words, before the service that
finds it. A unit is read the same way rebound and joined: its receive header, at
the head of the buffer or of the long place, then its frame.

The MAC bank's events (its raw, status and clear words) are bound to their
handler on line 19, P4, beside TIMG0 T0's; its enable word is the radio
task's, held as the port's guard, with the bound handler as the authority
of its enables. The handler samples RAW and STATUS, raises what they hold in a
latch, and acknowledges the sample; a fatal assertion's RAW word is kept
(the first until the window takes it) and the RAW sample acknowledged after
it. Whether an acknowledged fatal cause rises again at once is not
established. The handler pends the keeper for a receive; the window
takes the latch each round. The power bank is bound to no line; each run opens its enable
and masks it at its end.

The port is the radio level's one task (a level task on line 17, P2,
its timer TIMG0 T0 on line 18, P4); the session is a task of the application's
level. Both are private to the radio's owner, which runs on the application
level: an object the HIL console calls. What observes (the cold snapshot,
read at the composition) answers at once, also while a command works;
each command the owner hands to the port through the radio's hand-over (`src/radio.rs` of the
sender, shared by path), asks of the session, or both, and answers with their results. Nothing of the HIL
agent is named on level 2 but the service's request and answer types as
data: the radio level's task refuses what it cannot do in its state by its
result, and the owner relays that answer.
