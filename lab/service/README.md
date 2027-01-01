# LAB service

`oer-lab-service` is the one owner of the stand: one process per host
holds its queue, its leases and every access to its hardware. `cargo stand`,
`cargo fw` and `cargo hil` are its clients; they build images, run
scenarios and their own commands, judge results, and ask the service for
every lease and every operation on a board, a hub port or the router. They
build against its protocol and client ([`oer-lab-client`](../client/README.md))
and the records they exchange ([`oer-lab-records`](../records/README.md))
only: the service, the board drivers, the laptop's radio, the phone's ADB and the router's SSH stay out of their
builds (`oer-tools-test-layers` checks the lock). The tools are trusted: nothing
keeps a process from opening a port or the router's SSH itself, and nothing
needs to.

## Running it

The service is a library; `cargo stand`'s executable
([`oer-lab-stand`](../stand/README.md)) runs it as `stand serve`. Each tree
publishes its own run of the service: that executable, beside a copy of the
tree's files the service reads (`oer_build_chip_profile::service_inputs`: every
chip's facts and register model), under
`$XDG_DATA_HOME/open-esp-radio/stand-tool/runs/<id>`, `<id>` a digest of those
bytes. `cargo stand install` installs two systemd user units, once:

- `oer-lab.socket` holds the stand model's socket,
  `$XDG_RUNTIME_DIR/open-esp-radio/lab.sock`, and hands it to the service: a
  client that connects while the service restarts waits for it.
- `oer-lab.service` starts `stand-tool/current/stand serve`, the published
  run, from the time the user logs in; a service that ended for another run
  stays down until the socket's next connection starts it again.

Every `cargo stand` command greets the service with its tree's run
(`cargo hil` and `cargo fw` run `cargo stand follow` once first):

- A service of the same run serves it.
- A service of another run or protocol that holds no lease, no queue and no
  recovery (one past its deadline included) answers that it ends, writes
  that answer and ends. The client publishes its run (`current` then names
  it, and every other run is removed), and the socket starts it.
- A service of another run that holds something serves the client of the
  same protocol and names whose lease kept it. A client of another protocol
  is answered `Busy` with the holder (a lease's owner, a queued request, or
  the recovery of a resource, such as each board's recovery right after a
  start), whether it brings a run or not, and waits for it. Nothing is
  preempted.
- A client of another protocol without a run, to an idle service, is refused:
  it cannot start a run of its own (`cargo stand follow` first).

So a change of the stand's logic, of its protocol or of the facts it reads
runs without a step by hand. Two trees in turn restart the service at each
alternation. The hello and its three answers keep their bytes across every
protocol version, and a change of the state's schema changes the protocol's
number, so that an older client meets the newer service rather than an
older service the newer state.

Started by hand without a socket handed over (`stand serve --root
REPOSITORY`), the service binds the socket itself (`$OER_LAB_SOCKET` moves
it). A lock in the stand's directory (`service.lock`) keeps a second
instance out.

The service's state lives in `$XDG_STATE_HOME/open-esp-radio/arbiter`
([`oer-lab-arbiter`](../arbiter/README.md)): the restrictions on the stand
must survive what a cache may lose. Before the stand file exists (`cargo
stand init` writes it) the stand has no resource; `Request::Reload` reads it
once it does.

## Protocol

One Unix stream socket ([`protocol`](../client/src/protocol.rs)). Every
frame is a big-endian `u32` length, one kind byte and the payload: a JSON
request or reply, or the bytes of an operation's stream after its `u64`
identity. Frames are at most 1 MiB. The first request is `hello` with the
client's protocol version and its run (above).

- A lease belongs to the connection that acquired it, with a token. A
  command the client runs under the lease (`cargo stand lease -- CMD`) is
  the client's own child: on a terminal it shares the terminal's
  foreground job, reads it and takes its Ctrl-C itself; otherwise it owns a
  process group. It gets a token in `OER_LAB_LEASE`;
  a client inside it joins the lease for the claims it names, which the
  token must allow, and gets a token of its own allowing those claims only:
  each level of delegation narrows. An ended lease's tokens join nothing.
- An operation runs on the service's drivers and streams its output to its
  client and its client's input to it. Output waiting for a slow reader is
  bounded on both sides (1 MiB): what does not fit is dropped and counted,
  never waited for, so neither the hardware work nor the replies behind it
  wait for a reader. Input flows by credit: a client sends at most 64
  frames ahead of what the operation took; input beyond the window fails
  the operation with that reason.

## Life cycle

A lease is granted once the scheduler serves it; then the drivers prepare
its resources (of the real stand the phone and the laptop's radio alone have something to prepare), and only
once the preparation left the lease does its client hear the grant. A
resource that cannot be prepared ends the lease, which recovers it, and
the client hears why.

A lease ends when its client releases it, when its connection is lost, at
the hard limit, on a person's preemption, or for waiting stand maintenance;
a revoked lease's client hears why. Its operations are told to stop first,
and the lease ends only once each returned: a driver ends the hardware work
and the programs it started (a flash, OpenOCD) before its operation
returns. Then every stateful resource it held goes to its driver's
recovery, which brings it to its end state actively, whatever the lease
did, and only a confirmed end state makes it ready again. A client that
releases its lease hears the end once every recovery ended, with each
resource left unavailable and why (`Client::release` answers `Ended`: clean,
unavailable with each resource and why, or unheard). `cargo fw` and `cargo
stand` print their work's result first and the end beside it; they keep
the work's exit code, except that work which passed (0) and an end that is
not clean exit 3. `cargo hil` fails its run on such an end. A recovery has a deadline (180 s); one past it
leaves the resource unavailable, untouched until the driver returns. A
driver that panics confirms nothing: its resource is left unavailable for
that, with an unknown emission, and no longer counts as recovering, so a
person returns it (`cargo stand devices release <board> --confirm …`) as
any unavailable resource. A
driver has returned before its confirmation makes the resource ready, so
the next lease's end never finds the earlier recovery still running. A grant
the service could not persist is refused. A restart ends every lease still
held as abandoned and recovers its resources before granting them again.

## Drivers

[`stand`](src/stand.rs) drives the real stand through `oer-lab-board` and
`oer-lab-router`. A board's radio works only on its image's command, so a
board has no end state to prove, and an operation on a board (a flash, a
reset, a console, a power cycle) needs only the board: the air is claimed
by the run that commands a radio (a HIL scenario declares it). A router
operation turns the router's own radio on and needs a lease that holds
the air, shared at least.

- **A lent board is held** (`oer_board_device::hold`) from its grant to the end of its reset behind the lease, by the
  lease's owner and work: `cargo fw --direct` is refused by that name, also while nothing has the board's port open. A
  board that somebody uses past the service is not lent, by that one's name, and not reset either.
- **Boards.** Each board has one owner in the service: its operations take
  turns in the order they asked (two operations of one lease never drive one
  board at once). After a lease, a board that resets over its USB
  Serial/JTAG (`usb-jtag-rts`, wherever its ladder lists it) is reset into
  its image over RTS, which stops what the lease left running; it is ready
  again whatever the reset did, and a failed reset is only logged. Any other board (an ESP32-C5, reset only by
  JTAG and power) is not reset: it is ready at once. A release that
  answers without an unavailable resource does not confirm a reset.

  Operations: write and start an image (journaled); write an image held in
  its ROM loader and start it by its console's reset, streaming that console
  from before the reset until the client cancels (`FlashConsole`: one reset,
  the board's port held from the write on); reset (through a path,
  or the first reset the stand file lists), the console as a duplex stream,
  a watched power cycle and its proof of power loss, where a board is
  attached and what it carries, and the detection of every attached board's
  chip under a lease of the whole stand (`cargo stand init`). A board whose
  chip has no profile (an ESP32-C5 peer) has only the operations that need
  none: a reset and a watched cycle through its hub port's power, its console
  without a reset and its description, which names why the others are
  refused. A write, an RTS, JTAG or download reset, the first listed reset,
  a console opened by a reset, a write into the console and the proof of
  power loss need the profile.
- **Hub ports.** A port is switched off and on only under a lease of
  `hub-port:LOCATION:PORT`. The service runs `uhubctl` for every report.
- **The laptop's radio.** It is a resource when the stand file's
  `[local_station]` names an interface ([`oer-lab-laptop`](../laptop/README.md)).
  Its end state: the host's interface alone on it, managed and down, and the
  radio switched off, no network and no client of ours on it. A capture on it follows the rules of
  the router's below; an access point and a client need a lease that holds the air.
- **The air observer.** It is a resource when the stand file has an `[air_observer]`: an OpenWrt host of its own, reached
  over SSH as the router is, whose radio listens, and sends for as long as it is the second router
  ([`Operation::SecondRouter`](../router/README.md#the-second-router)), under a lease that holds the router and the air as well. So it hears a channel on which the router serves and
  the laptop takes part. Its end state: it answers, and no capture of ours is on it, nor what makes it an access point. One that is switched off closes the
  air to nobody, and is asked again as the service starts. It hears no HE frame, and misses
  some of the others (`Operation::Observe`).
- **The phone.** It is a resource when the stand file names a `[phone]`
  ([`oer-lab-phone`](../phone/README.md)): a person's, which may be away. The
  grant of a lease that names it switches its Wi-Fi on and refuses one that is
  away. Its end state: nothing of ours on it, which is known without asking
  where nothing was put there. One that is left unavailable closes the air to
  nobody. Joining and pinging need a lease that holds the air.
- **The router.** It is a resource when the stand file names a `[router]`.
  Its end state: no client of ours with its rules, the stand's AP section disabled with the rest of its
  configuration kept, and its radio quiet: netifd's status (`ubus call
  network.wireless status`) shows the radio's configuration applied, not
  pending, and `iw dev` lists no interface of any type on the radio's PHY
  (`iwinfo nl80211 phyname`). Both views must answer; one that fails
  leaves the router unavailable, never parked. Its radio's airtime queue
  limits (mac80211's AQL, `aql_txq_limit`) are back at mac80211's defaults
  of 5000/12000 µs in every access category. The restore reads first;
  categories away from the defaults are journaled as intended, written,
  read back and journaled as confirmed or unconfirmed. A radio without that
  debugfs file has none to restore. The quiet radio and the limits are both
  attempted, and the router is ready only when both are confirmed. A run's
  profile enables the section again. Its operations are the logic of
  `oer-lab-router`: the AP profile on a channel the stand file allows (its
  isolated network forwarding UDP and TCP with one host when the run names
  it), its stop and its start, the station, DHCP and ping views, the station network's DHCP server
  stopped or serving, a deauthentication, the
  routed network's check, the echo and departure observers, and the radio's
  airtime limits read back or set for one access category, on the radio and
  optionally on one station's own limits (mac80211 keeps a station's limits
  that differ from the radio's old ones). A set needs the router held
  exclusively and lasts until the lease ends (`cargo stand router
  set-airtime` inside `cargo stand lease --stand`). The journal takes its
  intent under the lease's owner before anything is written, then the
  confirmed or unconfirmed result; an intent the journal refuses writes
  nothing, and an unconfirmed change is never retried. A station's own
  limits end with the station. Each of these needs a lease that holds the air,
  for the router's radio sends; a monitor capture sends nothing and does not.
  It listens only on a channel that lies in a range of the air which some lease
  claims, its own or another's: the channel of the run that it stands beside. The
  channels of the stand file are the access point's. It needs the router held
  exclusively: it streams one channel's pcap, at the width asked for, as the operation's output
  alone, until the operation stops, and tells its client `Ready` (a reply
  apart from the bytes) once `tcpdump` listens (`oer-lab-capture::monitor`), and
  its result names, by the router's clock that stamps the frames, from when
  until when it surely listened; an
  output its client does not take ends it, and the bytes refused are
  reported lost. The service
  probes the equipment it reaches over SSH (the router, the air observer)
  under a lease that holds the router; the host's own radios are probed by
  `cargo stand fixtures` itself and run by their fixture launchers.

## Checks

```console
cargo test -p oer-lab-service
```

The tests run the service in the test process with fake drivers and talk to
it over socket pairs: protocol versions, conflicting and independent leases,
a client lost during hardware work, a failed and a late recovery, a restart
with a lease held, stale confirmations, a slow reader and an unread
operation, revocations, joined clients and the narrowing of their tokens,
input by credit and beyond the window, a release that waits for its
recoveries, a board granted and released again right after its recovery's
confirmation, a hello of another run that waits for them, a grant that cannot be prepared,
the first operation after a grant and an unrecordable grant; the turns of
operations on one board, a board leased and used while the router is
unreachable, the operations that need the air, and the router's PHY judged
by both views.
