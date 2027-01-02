# HIL harness

`oer-hil-host-harness` is the life cycle of a HIL scenario program. A scenario
(`Scenario::new`) names its image (`oer_build_image_build::images`) and the keys
of the services that image must serve, and gives its cases in groups, each
for a build (`Group::any`, or `Group::built(&[(role, features)], cases)`: the
image of each role named, built with exactly those features). Each case says how long it may take. `main` then:

1. finds each role's board and the way to it ([`lab/access`](../../../lab/access/README.md)): directly, on a computer
   without a laboratory or with `--direct`, or through the LAB service. A scenario of one board that needs neither the
   air nor equipment runs on either. Another is refused here on the direct way, before the build, and says what it
   lacks: "this needs a laboratory: 2 boards at once, the air, its router";
2. builds each role's image through the image pipeline, before it waits for
   the board, with the features the run names for it in Cargo's words
   (`--no-default-features`, `--features <role>=<feature>`, repeated or
   comma-separated; a bare `--features <feature>` for a scenario of one
   device, refused by name for one of several; a role the scenario does not
   have is refused; the package's defaults otherwise), at the product's level or that of speed
   (`--level speed`), and every image
   shuffled by the one seed of `--layout-seed <number>`, if it is given
   ([layout seed](../../../soc/espressif/family/contracts/layout/README.md#layout-seed)).
   An image that breaks a check goes on no board: the run ends here and names the check,
   unless the command has `--diagnostic`, which is for probes alone
   ([`cargo fw`](../../../tools/fw/README.md));
3. holds the board (`--board`, or the one board of the image's chip, in a laboratory the one with
   the `dut` role); through the LAB service
   ([lab/service](../../../lab/service/README.md)) by a lease, under which the service runs every
   operation on it; then the air, shared, only for a scenario whose cases turn a
   radio on (`Scenario::using_air`), exclusively for one whose cases measure
   it (`Scenario::using_air_exclusively`); of the stand's other equipment
   what the groups of the run's cases name (`Group::leasing`), all in one
   lease: a resource (`Need::Exclusive`), which is refused before the build
   where the stand file does not name it, or the channel that the
   cases use (`Need::Air`), by which another program's capture finds them;
4. writes the image unless the board's receipt says it runs
   it; the service records the write in the board journal;
5. opens the board's console with a reset and starts the link on it, through a local socket that the link reads as its
   serial line;
6. checks that the running image is the built one (Hello's `image_crc32`
   against the bundle's runtime CRC-32, also after a reboot) and that its key
   pages hold every required key: a build without a service the scenario
   requires (a measuring build without the fault service) is refused there;
7. runs the cases of the groups this run's build is for: a group for another
   build is another run's, which `cargo hil run` makes behind this one ([the plan](#the-plan)); a run whose
   build no group is for is refused before the build, the groups' builds
   named, and a case name is the scenario's once, in one group (`--case`
   selects some, refused for a case of another build, which it names;
   `--list` prints every case with its build), printing
   each outcome as soon as it is known, and each measurement a case records
   (`Cx::measure`) when it records it. Every run that opened its session
   writes `target/hil/runs/<scenario>-<time in ns>/results.json` once the lease
   is released. The file opens with the checkout's `tree` and `dirty` paths,
   read by `git -C <checkout>` before the build (`Checkout::discover`). Then
   come the outcomes ([verdicts](#verdicts)), what `ended` the run early, or null, the measurements, the cleanup, the verdict and the
   build (`build`: the features and the instrumentation the bundle recorded,
   `Cx::built`; `layout_seed`: the seed it recorded, or null; `elf`: the names of the
   image's ELF files in the same folder; `broken_checks`: each check of the linked image
   that it did not pass and that did not refuse it) and `diagnostic`, whether the command had the
   flag. The run's last line names the flag and those checks too;
8. checks the device at the end of the cases: one that runs the built image
   and left no request unconfirmed ends clean; one with a request whose
   outcome is unknown, or whose image does not answer, is reported. The
   harness climbs no reset ladder. A cancelled program judges nothing;
9. releases the link, then lets the board go; the image runs on. A lease is finished: the service resets the board
   into its image and answers with what it left unavailable, which keeps a passing scenario from
   passing (`cleanup:` names it). On an error, a cancellation or a stage of
   opening that failed the lease is released without that answer.

A run that got no device writes the file too, without devices: each case is there as skipped.

## A guest

A scenario may name an image of the ESP-IDF catalog (`Scenario::visited_by`), which is built with its own images before
anything is held. A case asks for it with `Cx::guest(role, protocol)`: the device's link is let go, the image is written
under the lease that stands, and the case speaks to it by the lines of the stand's peers (`Guest::ask`), whose first word
alone is ever told. The case itself is lent by `Guest::case`, for the stand's equipment meanwhile; the device has no link
then. **As the guest goes, by `Guest::ends` or by any way out of the case, the scenario's image is written again**, and the
device goes on as a new boot of it. A guest that refuses, says nothing or is not written leaves the case not judged.

## Verdicts

| In the file | What it says | Exit code of a run whose worst it is |
| --- | --- | --- |
| `passed` | Every check of the case held, in its time | 0 |
| `skipped` | It never began: the run ended before it, it did not fit into the run's time, or a request of the boot has no answer yet. **That is no pass** | 2 |
| `not-judged` | It ran and says nothing of the device, for the `cause` beside it | 2 |
| `defect` | The scenario itself is wrong: a role or a profile that it did not declare, a panic of its code | 3 |
| `failed` | The device refuted it | 1 |

The later ones outrank those before them. A cause is `stand` (boards, equipment, this host), `link` (a request without an
answer, a start that said nothing), `evidence` (all worked, and what the case judges by did not come: a frame that an ear
missed, a stack that was not compared), `time` or `cancelled`. A case returns `Failure::Fail`, `NotJudged` with its cause or
`Defect`; the other two are the runner's. An entry of `outcomes` has `case`, `verdict`, `cause` with `not-judged` alone,
`reason`, `seconds`, none for one that never began, and `within`, its limit.

What goes wrong between the cases is none of them: it is the run's `ended`, with a cause and a reason, and keeps the run
from a pass.

## Limits

`Case::within` covers the case with its resets and the ends of its operations. Every wait of `Cx`, on a device or an
operation, takes the lesser of its own limit and of what is left; `request` alone keeps its own. Past the limit nothing is
judged but a failure, a pass neither. A case that waits elsewhere, on a socket of its own, does not hear it: such a wait has
a limit in the case. One that still goes on 30 s past its limit has its run cancelled, as by a signal, and a minute behind
that the program ends without results, and the LAB service takes the boards back.

`--within <minutes>` bounds a run from its lease on: a case whose limit does not fit into what is left is skipped.

## The plan

`--plan` prints a line of JSON for each run that the chosen cases need (`build`, `cases`, `seconds`: the sum of their
limits), and `--step <n>` is the n-th of them. `cargo hil run` asks for the one and starts the others
([`oer-hil-host-cli`](../cli/README.md)). Cases for any build go on the images as they are.

## What a case has

A case talks to the device through `Cx`:

| Method | Gives |
| --- | --- |
| `call`, `request` | A request's typed response; `call` turns errors into the case's failure, `request` returns them as they came |
| `reset` | A new boot of the same image through the first rung of the board's ladder and a reopened console; a first rung that fails is the failure by its name, with the rung's own error saying whether the board was touched, and no other is tried; the boot seen last, also before a failed reset, is no reset |
| `operate` | An operation of the LAB service beside the case (`Operating`), under the run's lease: `ready` waits until it says that it is, `end` stops it and gives its file, the count of its octets and its result, each wait with the limit that the case names. Dropping it asks for its stop alone. A thread writes its octets to `<case>-<name>` of the run's folder as they come; one that is lost or not written stops the operation and fails it, and the case is not judged. The runner awaits the end of every operation before the next case begins, up to a minute, and keeps its file and result as the measurement `operation/<name>`; one that runs still ends the run |
| `power_cycle` | A new boot behind a cut of the board's supply, by its hub's port. On the direct way no hub is known, so the case is not judged, and says to unplug the board and plug it in |
| `leaves_its_boot`, `follow_restart` | How long after the call the device left the boot the case is on, by the loss of its console or another boot's frame on it; then the new boot, known by its number and not by the console, which some resets leave open |
| `follow_restart_unread` | As `follow_restart`, with nobody at the console for the time given: the device starts as on a charger, and each line of its bootstrap waits for a reader |

**The stacks.** At the end of each case, and before each reset that the case makes, the
harness asks each device how deep the stacks of its program went (`base/stacks`, which every image
serves) and puts them beside the bounds that the image's build proved. A stack deeper than its
bound fails the case, whatever the case itself said: the stack analysis has a defect. A stack without a
whole proof whose size the image declares is held against that size, and the measurement says that it is
declared and not proven; one written to its last word fails the case, for it may have gone deeper. Where the
image has neither, or the device runs on and does not say, the case that would pass is not judged: "the
stacks were not compared". A boot that ended by itself took its paint along and is noted alone. The
depths and the bounds are the measurement `<role>/stacks`; a depth below its bound proves nothing.

**The clock.** As a case begins, as it ends and before each reset that it makes, the harness asks each device for its time
(`base/time`, 64 bits of microseconds). Between two answers of one boot as much has to pass there as at this computer, to a
second, for the whole time that an answer may have been on its way. A clock that stepped fails the case, with how far, which
way and by which bits of a count of 16 MHz: of two sister chips it is told that the system timer loses its upper bits now and
then. A device that does not answer, or says that it has no time, says nothing of its clock, and the case is judged as it would be. What passed is the
measurement `<role>/clock`; a boot that began in a case and ended with it was asked once or never, and has none.

**The interrupts that nobody serves.** With the stacks each device is asked which lines raised an interrupt
that its image has no handler for (`base/unserved`). The chip closed each at its first entry, so the program
ran on, and what raised it is not what the image thinks it is. Such a line fails the case at whose end it
was told first; its mark stays until a reset and fails no later one. A case that raises one says so
(`raises_unserved`).

**`--profile[=MICROS]`** prints, for each case and device, which functions its
hart was in, by a tick every 250 us or as given. The image serves
`profile/sampler` ([the service](../../services/profile/README.md)). The ticks
are told by a stream while the case runs, and taken at its end; the functions are those of the image's two ELF files and of the pinned ROM. A
profile decides no case, and one that did not come is said. A scenario whose
cases judge it has it always (`Scenario::profiled`, `Cx::profile`).

A refusal, a payload of another type or a reboot fails the
case; with a request that was not sent or got no response, a broken
link or a cancellation it is not judged, and behind an unconfirmed request
the rest of its boot is skipped. The program prints the device's
diagnostic lines, those of its log as text by the image's `texts.json` (copied into the run's folder),
and how many were lost after each case; at the end of the
cases, for each device, a line for each boot its links counted with device
messages missing from its sequence or unawaited, once however many links
counted it, and one for the frames their decoders began and discarded
(bytes between frames are not counted), none for clean links and none
deciding a verdict. The opening goes on where its console closes: the
first start of a healthy image may be the reset of the whole chip that the program before it
asked for. A link a reset or a restart lets go
hands its lines and its counters on to these. A boot after a reset or a restart
that says no Hello on any of the link's asks is looked at before anything
resets the board: its console is opened anew and the image asked; a board
that answers is alive, and its link's counters (`base::GetLinkHealth`:
frames written and dropped, notes dropped) are kept; one that does not is
examined by its JTAG (`Operation::Examine`): each hart's `pc`, `mcause`,
`mepc` and `mtval` or why it was not read, the reset cause, and `pc` and
`mepc` named by the function of the run's runtime or bootstrap ELF that
holds them. The record is printed and kept in the results file beside the
case, as the measurement `<role>/no-hello`; the case stays not judged. A board that comes
back from a reset by itself says how the start before it ended: that line is printed, and below it
each address of code in it (`mepc`, `ra`, the instruction of a refused access, an interrupted `pc`,
where each hart stood) with the function that holds it and the distance from its start. The debugger that halts
hart 0 switches the RTC watchdog off (OpenOCD's script for the S31), so after an examination a
hart that hangs or locks stands until the board is reset. Then it prints the cleanup
and the summary, and exits by the worst verdict. A passing scenario whose cleanup was not clean
exits 2; a recovery never turns a failure into a pass. The files it writes
are the run's folder: the results file of step 7, those of the operations
beside it, and each image's two ELF files (`<role>-runtime.elf`,
`<role>-bootstrap.elf`), copied right after the build, since another build may
write over them while the run waits for its board; the profile and the
examination read these copies. A run that is cited is copied out of `target/`
whole: `cp -r target/hil/runs/<run> ~/.local/share/open-esp-radio/evidence/<task>/`.
Behind an exception inside an interrupt come the calls that it ended, a line each, up to the code
that the interrupt found running (`GetCrashStack`, `DeviceCx::crash_chain`), or the reason why the
chain is cut.

`main` first lowers the program's heap to `TOOL_DATA_BYTES`
(`oer_host_os_process::heap`): the images are built and checked in its
own process. At the limit an allocation fails with "memory allocation of
N bytes failed" and the program aborts. A program it starts through the
stub runs without the limit; one a case starts with `std`'s `Command`
inherits it.

A program killed outright leaves no child running (each child's parent is a
stub of `oer-host-os-process`, which ends its group when the program is
gone), the arbiter powers the board's hub port back for the next holder,
and the next session resets the board and checks its image before any case.

```console
cargo test -p oer-hil-host-harness
```
