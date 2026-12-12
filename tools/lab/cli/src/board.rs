//! `cargo stand board reset|check|console|send|soak`: the stand's own ways to
//! reach a board's port.
//!
//! Opening a USB serial port with the default modem lines resets an
//! Espressif chip, and a UART bridge's lines drive EN and BOOT, so only the
//! LAB service opens board ports: these commands lease the board from it
//! and ask it for each operation.

use std::time::{Duration, Instant};

use crate::Result;
use oer_tools_lab_client::{
    client::{Client, Input},
    protocol::{Operation, Request},
};
use oer_tools_lab_model::rom::ResetPath;
use oer_tools_os_clock::{HostClock, Mailbox, Received, WaitClock, span};
use oer_tools_repository_checkout::Checkout;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Via {
    /// Pulse RTS on the chip's USB Serial/JTAG port, the boot strap released.
    Rts,
    /// Reset the CPU through the chip's JTAG with OpenOCD.
    Jtag,
    /// Cycle the power of the board's hub port, then, as soon as its USB
    /// returns, reset it into the ROM's download mode: the stand's way into a
    /// board whose image switches its USB Serial/JTAG off.
    Download,
    /// Cycle the power of the board's hub port: off, then on. The
    /// stand's only way to switch a hub port; a lease runs no `uhubctl`.
    Power,
}

/// `cargo stand board reset|check|console|send`.
#[derive(Debug, clap::Subcommand)]
pub(crate) enum BoardCommand {
    /// Reset a board and print the reset reason its ROM reports.
    Reset {
        #[arg(value_name = "NAME|MAC")]
        board: String,
        #[arg(long, value_enum, default_value = "rts")]
        via: Via,
    },
    /// Examine a board by its JTAG without a reset and without a power
    /// cycle: each hart's pc and cause registers, or why it could not be
    /// read, and its reset cause. The chip runs on after it.
    Examine {
        #[arg(value_name = "NAME|MAC")]
        board: String,
    },
    /// Report whether a board is attached and answers, what it runs and how
    /// the stand reaches it, without resetting it.
    Check {
        #[arg(value_name = "NAME|MAC")]
        board: String,
    },
    /// Print a board's console for a bounded time without resetting it.
    Console {
        #[arg(value_name = "NAME|MAC")]
        board: String,
        /// How long, e.g. 10s or 2m.
        #[arg(long = "for", default_value = "10s", value_parser = parse_duration)]
        duration: Duration,
        /// End at the first line containing this text; fail when none does.
        #[arg(long)]
        until: Option<String>,
    },
    /// Send commands of the peers' text protocol to a board's console without
    /// resetting it, one after another, printing what the board says up to
    /// each `@OK`/`@ERR` answer; stops at the first `@ERR` or a missing answer.
    /// A command that makes a peer transmit runs under a lease holding the
    /// air (`cargo stand lease --air exclusive -- …`).
    Send {
        #[arg(value_name = "NAME|MAC")]
        board: String,
        /// How long each command may take to answer, e.g. 10s or 2m.
        #[arg(long, default_value = "10s", value_parser = parse_duration)]
        timeout: Duration,
        /// The commands, each one line, e.g. `SYNC`.
        #[arg(value_name = "COMMAND", required = true)]
        commands: Vec<String>,
    },
    /// Reset a board again and again through each path, stopping at the
    /// first reset after which it does not boot; the result is journaled.
    #[command(group(clap::ArgGroup::new("length").required(true).args(["cycles", "duration"])))]
    Soak {
        #[arg(value_name = "NAME|MAC")]
        board: String,
        /// Cycles to run; one cycle resets through each path once.
        #[arg(long)]
        cycles: Option<u32>,
        /// How long to run, e.g. 8h.
        #[arg(long = "for", value_parser = parse_duration)]
        duration: Option<Duration>,
        /// Reset paths, each once per cycle.
        #[arg(long, value_enum, value_delimiter = ',', default_value = "rts")]
        via: Vec<Via>,
        /// Cycles per lease; other owners may use the board between them.
        #[arg(long, default_value_t = 10)]
        batch: u32,
    },
}

impl Via {
    fn path(self) -> ResetPath {
        match self {
            Self::Rts => ResetPath::Rts,
            Self::Jtag => ResetPath::Jtag,
            Self::Power => ResetPath::Power,
            Self::Download => ResetPath::Download,
        }
    }
}

fn parse_duration(text: &str) -> std::result::Result<Duration, String> {
    oer_tools_lab_arbiter::parse_duration(text).map_err(|error| error.to_string())
}

/// A board of the stand file, resolved for a command.
struct Target {
    /// Its stand-file entry.
    board: oer_tools_lab_model::Board,
    mac: oer_tools_lab_model::DeviceId,
}

fn target(board: &str) -> Result<Target> {
    let stand = oer_tools_lab_model::Stand::load(
        &oer_tools_os_durable::Host,
        &oer_tools_lab_model::paths::stand_file()?,
    )?;
    let entry = stand.resolve(board)?.clone();
    Ok(Target {
        mac: entry.device_id()?,
        board: entry,
    })
}

/// A lease of `target`'s board.
fn lease(target: &Target, owner: String, work: String) -> Result<Client> {
    crate::service::lease(
        owner,
        work,
        vec![oer_tools_lab_records::claims::Claim::board(
            &target.board.mac,
        )],
    )
}

/// Reset `target`'s board through `path`; the ROM's reset line.
fn reset(client: &mut Client, target: &Target, path: ResetPath) -> Result<Option<String>> {
    Ok(serde_json::from_value(crate::service::run(
        client,
        Operation::Reset {
            board: target.board.mac.clone(),
            path: Some(path),
        },
    )?)?)
}

/// A console's lines, each, or the error that ended its reads.
type Lines = Mailbox<std::io::Result<Vec<u8>>>;

/// `target`'s console lines, opened without a reset.
fn console_lines(client: &mut Client, target: &Target) -> Result<(Lines, Input)> {
    let console = client.start(Operation::Console {
        board: target.board.mac.clone(),
        reset: false,
    })?;
    let input = console.input();
    Ok((crate::service::lines(console), input))
}

pub(crate) fn board(
    ctx: &Checkout,
    owner: String,
    command: BoardCommand,
) -> Result<std::process::ExitCode> {
    match command {
        BoardCommand::Reset { board, via } => {
            let target = target(&board)?;
            let mut lease = lease(&target, owner, format!("board reset {board} --via {via:?}"))?;
            let line = reset(&mut lease, &target, via.path())?;
            println!(
                "{board} ({}) reset via {}: {}",
                target.mac,
                format!("{via:?}").to_lowercase(),
                line.as_deref()
                    .unwrap_or("no ROM reset line on its console")
            );
        }
        BoardCommand::Examine { board } => {
            let target = target(&board)?;
            let mut lease = lease(&target, owner, format!("board examine {board}"))?;
            let examination = crate::service::run(
                &mut lease,
                Operation::Examine {
                    board: target.board.mac.clone(),
                },
            )?;
            println!("{}", serde_json::to_string_pretty(&examination)?);
        }
        BoardCommand::Check { board } => {
            let target = target(&board)?;
            let mut lease = lease(&target, owner, format!("board check {board}"))?;
            check(&target, &mut lease, &board)?;
        }
        BoardCommand::Console {
            board,
            duration,
            until,
        } => {
            let target = target(&board)?;
            let mut lease = lease(&target, owner, format!("board console {board}"))?;
            let log = ctx
                .root
                .join("target/hil/console")
                .join(target.mac.compact());
            std::fs::create_dir_all(&log)?;
            let log = log.join(format!(
                "console-{}.log",
                oer_tools_os_durable::unix_seconds()?
            ));
            let (lines, input) = console_lines(&mut lease, &target)?;
            let seen = capture(&lines, &HostClock::new(), duration, until.as_deref(), &log)?;
            let _ = input.cancel();
            eprintln!("stand: console of {board} written to {}", log.display());
            if until.is_some() && !seen {
                return Ok(std::process::ExitCode::FAILURE);
            }
        }
        BoardCommand::Send {
            board,
            timeout,
            commands,
        } => {
            let target = target(&board)?;
            let mut lease = lease(&target, owner, format!("board send {board}"))?;
            let (lines, input) = console_lines(&mut lease, &target)?;
            let ended = send(
                &lines,
                &HostClock::new(),
                &mut |bytes| input.send(bytes),
                &commands,
                timeout,
            );
            let _ = input.cancel();
            return ended;
        }
        BoardCommand::Soak {
            board,
            cycles,
            duration,
            via,
            batch,
        } => return soak(ctx, owner, &board, cycles, duration, &via, batch.max(1)),
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// Whether a reset's ROM line shows the board booting from flash, or why not.
fn booted(line: Option<&str>) -> std::result::Result<(), String> {
    match line {
        None => Err(String::from("no ROM reset line on its console")),
        Some(line) if line.contains("DOWNLOAD") => {
            Err(format!("its ROM waits for a download: {line}"))
        }
        Some(_) => Ok(()),
    }
}

/// `cargo stand board soak`: batches of cycles under their own leases, ending
/// at `cycles`, after `duration`, or at the first reset that did not boot.
fn soak(
    ctx: &Checkout,
    owner: String,
    board: &str,
    cycles: Option<u32>,
    duration: Option<Duration>,
    via: &[Via],
    batch: u32,
) -> Result<std::process::ExitCode> {
    let target = target(board)?;
    let started = Instant::now();
    let done = |cycle: u32| {
        cycles.is_some_and(|cycles| cycle >= cycles)
            || duration.is_some_and(|duration| started.elapsed() >= duration)
    };
    let (mut cycle, mut resets, mut failure) = (0_u32, 0_u32, None);
    'soak: while !done(cycle) {
        let mut leased = lease(
            &target,
            owner.clone(),
            format!("board soak {board} cycles {}..", cycle + 1),
        )?;
        for _ in 0..batch {
            if done(cycle) {
                break;
            }
            cycle += 1;
            for &path in via {
                resets += 1;
                let line = reset(&mut leased, &target, path.path())?;
                let name = format!("{path:?}").to_lowercase();
                match booted(line.as_deref()) {
                    Ok(()) => println!("{cycle} {name}: {}", line.unwrap_or_default()),
                    Err(why) => {
                        println!("{cycle} {name}: FAILED: {why}");
                        // What the board prints next is the evidence.
                        let log = ctx
                            .root
                            .join("target/hil/console")
                            .join(target.mac.compact())
                            .join(format!(
                                "soak-failure-{}.log",
                                oer_tools_os_durable::unix_seconds()?
                            ));
                        std::fs::create_dir_all(log.parent().ok_or("no parent")?)?;
                        if let Ok((lines, input)) = console_lines(&mut leased, &target) {
                            let _ = capture(
                                &lines,
                                &HostClock::new(),
                                Duration::from_secs(5),
                                None,
                                &log,
                            );
                            let _ = input.cancel();
                            eprintln!("stand: console after the failure in {}", log.display());
                        }
                        failure = Some(format!("cycle {cycle} via {name}: {why}"));
                        break 'soak;
                    }
                }
            }
        }
    }
    crate::service::client()?.administer(Request::Record {
        owner,
        device: Some(target.mac.to_string()),
        event: oer_tools_lab_records::journal::BoardEventKind::Soaked {
            paths: via.iter().map(|via| via.path()).collect(),
            cycles: cycle,
            resets,
            failure: failure.clone(),
        },
    })?;
    println!(
        "{board}: {resets} resets in {cycle} cycles: {}",
        failure.as_deref().unwrap_or("every reset booted")
    );
    Ok(if failure.is_some() {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    })
}

/// Print `lines` until the `@OK` (true) or `@ERR` (false) answer to
/// `command` in the peers' one grammar ([`oer_tools_lab_model::peer_line::parse`]), or
/// `None` after `duration` of `clock` or once the console ended; the error
/// a read of the console failed with. An answer naming another command,
/// such as noise a peer read while it booted, is only printed.
fn answer(
    lines: &Lines,
    clock: &dyn WaitClock,
    command: &str,
    duration: Duration,
    print: &mut dyn FnMut(&str),
) -> std::io::Result<Option<bool>> {
    let deadline = clock.now().saturating_add(span(duration));
    while clock.now() < deadline {
        match lines.receive(clock, deadline) {
            Received::Message(line) => {
                let line = line?;
                if line.is_empty() {
                    continue;
                }
                let text = String::from_utf8_lossy(&line);
                print(&text);
                match oer_tools_lab_model::peer_line::parse(text.trim()) {
                    Some(oer_tools_lab_model::peer_line::Line::Ok { command: about })
                        if about.eq_ignore_ascii_case(command) =>
                    {
                        return Ok(Some(true));
                    }
                    Some(oer_tools_lab_model::peer_line::Line::Err { command: about, .. })
                        if about.eq_ignore_ascii_case(command) =>
                    {
                        return Ok(Some(false));
                    }
                    _ => {}
                }
            }
            Received::Deadline | Received::Closed => return Ok(None),
        }
    }
    Ok(None)
}

/// Send each of `commands` through `write` once the previous one was
/// answered `@OK`, printing what the board says; a failure on the first
/// `@ERR` or on a command unanswered within `timeout` of `clock`.
fn send(
    lines: &Lines,
    clock: &dyn WaitClock,
    write: &mut dyn FnMut(&[u8]) -> oer_tools_lab_client::client::Result<()>,
    commands: &[String],
    timeout: Duration,
) -> Result<std::process::ExitCode> {
    for command in commands {
        let Some(name) = command.split_whitespace().next() else {
            return Err("an empty command".into());
        };
        if command.contains('\n') {
            return Err(format!("the command `{command}` spans lines").into());
        }
        write(format!("{command}\n").as_bytes())?;
        match answer(lines, clock, name, timeout, &mut |text| println!("{text}"))? {
            Some(true) => {}
            Some(false) => return Ok(std::process::ExitCode::FAILURE),
            None => {
                eprintln!("stand: no answer to `{name}` within {}s", timeout.as_secs());
                return Ok(std::process::ExitCode::from(2));
            }
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// Copy `lines` to the terminal and `log` until `duration` of `clock`
/// passes, the console ends or a line contains `until`; returns whether one
/// did, or the error a read of the console failed with.
fn capture(
    lines: &Lines,
    clock: &dyn WaitClock,
    duration: Duration,
    until: Option<&str>,
    log: &std::path::Path,
) -> Result<bool> {
    use std::io::Write as _;
    let mut file = std::fs::File::create(log)?;
    let deadline = clock.now().saturating_add(span(duration));
    while clock.now() < deadline {
        match lines.receive(clock, deadline) {
            Received::Message(line) => {
                let line = line?;
                if line.is_empty() {
                    continue;
                }
                file.write_all(&line)?;
                file.write_all(b"\n")?;
                let text = String::from_utf8_lossy(&line);
                println!("{text}");
                if until.is_some_and(|until| text.contains(until)) {
                    return Ok(true);
                }
            }
            Received::Deadline | Received::Closed => break,
        }
    }
    Ok(false)
}

fn check(target: &Target, lease: &mut Client, board: &str) -> Result<()> {
    let mac = &target.mac;
    let described = crate::service::run(
        lease,
        Operation::Describe {
            board: mac.to_string(),
        },
    )?;
    let text = |key: &str| {
        described
            .get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("?")
            .to_owned()
    };
    println!(
        "{board} ({mac}): attached at {}, chip {}",
        text("port"),
        target.board.chip
    );
    // What the board runs is its receipt's; the journal is history.
    println!("  image: {}", text("image"));
    let arbiter =
        oer_tools_lab_arbiter::Arbiter::open(std::sync::Arc::new(oer_tools_os_durable::Host))?;
    match arbiter.journal().latest_flash(mac)? {
        Some(event) => println!("  last journaled flash: {event}"),
        None => println!("  last journaled flash: none"),
    }
    if let Some(maintenance) = crate::service::client()?
        .report()?
        .maintenance
        .into_iter()
        .find(|entry| *mac == entry.mac)
    {
        println!(
            "  maintenance by {}: {}",
            maintenance.owner, maintenance.reason
        );
    }
    let without_profile = described
        .get("without_profile")
        .and_then(serde_json::Value::as_str);
    println!(
        "  reset paths: {}",
        reset_paths(&target.board, without_profile.is_none())
    );
    if let Some(why) = without_profile {
        println!("  chip profile: none: {why}");
    }
    // A text-protocol peer answers SYNC; a HIL runtime answers only its binary
    // protocol, which the runner speaks; a board between leases waits in its
    // ROM's download mode and answers nothing.
    let (lines, input) = console_lines(lease, target)?;
    input.send(b"\nSYNC\n")?;
    let mut heard = Vec::new();
    let answered = answer(
        &lines,
        &HostClock::new(),
        "SYNC",
        Duration::from_secs(2),
        &mut |text| heard.push(text.to_owned()),
    )?;
    match answered {
        Some(true) => println!("  answers: the peer text protocol (@OK SYNC)"),
        _ if !heard.is_empty() => println!(
            "  answers: console output, no peer text protocol; last line: {}",
            heard.last().map(String::as_str).unwrap_or_default()
        ),
        _ => println!(
            "  answers: nothing within 2s (a HIL runtime speaks only the runner's protocol; \
             a board between leases waits in its ROM's download mode; a hung or halted chip \
             says nothing)"
        ),
    }
    let _ = input.cancel();
    Ok(())
}

/// The reset paths the service takes for `board`: RTS and JTAG need its
/// chip's profile, a power cycle only its hub port.
fn reset_paths(board: &oer_tools_lab_model::Board, profiled: bool) -> String {
    let power = board.reset.contains(&oer_tools_lab_model::ResetStep::Power);
    let paths = [
        (profiled, "rts"),
        (profiled, "jtag"),
        (profiled && power, "download"),
        (power, "power (hub port)"),
    ];
    let paths = paths
        .iter()
        .filter(|(reached, _)| *reached)
        .map(|(_, path)| *path)
        .collect::<Vec<_>>();
    if paths.is_empty() {
        "none".to_owned()
    } else {
        paths.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use oer_tools_os_clock::{Sender, VirtualTime};

    use super::*;

    #[test]
    fn a_board_without_a_chip_profile_reaches_only_its_hub_power() {
        let stand = |chip: &str, reset: &str| {
            oer_tools_lab_model::Stand::parse(&format!(
                "schema = 2\n[[board]]\nid = \"b\"\nusb-serial = \"02:00:00:00:00:01\"\n\
                 chip = \"{chip}\"\nreset = {reset}\n"
            ))
            .unwrap()
            .boards
            .remove(0)
        };
        let powered = stand("esp32c5", r#"["jtag", "power"]"#);
        assert_eq!(reset_paths(&powered, false), "power (hub port)");
        assert_eq!(
            reset_paths(&powered, true),
            "rts, jtag, download, power (hub port)"
        );
        let unpowered = stand("esp32c5", r#"["jtag"]"#);
        assert_eq!(reset_paths(&unpowered, false), "none");
        assert_eq!(reset_paths(&unpowered, true), "rts, jtag");
    }

    #[test]
    fn a_soak_counts_only_resets_that_boot_from_flash() {
        assert!(
            booted(Some(
                "rst:0x15 (USB_UART_HPSYS),boot:0x18 (SPI_FAST_FLASH_BOOT)"
            ))
            .is_ok()
        );
        assert!(
            booted(Some("rst:0x1 (POWERON),boot:0x4 (DOWNLOAD(USB/UART0))"))
                .unwrap_err()
                .contains("download")
        );
        assert!(booted(None).is_err());
    }

    /// A console that wrote `text` and is still open, and the time its
    /// readers wait on.
    fn lines(text: &[&str]) -> (Sender<std::io::Result<Vec<u8>>>, Lines, Arc<VirtualTime>) {
        let (sender, received) = oer_tools_os_clock::mailbox();
        for line in text {
            sender.send(Ok(line.as_bytes().to_vec())).unwrap();
        }
        (sender, received, VirtualTime::new())
    }

    #[test]
    fn a_console_that_cannot_be_read_is_an_error_not_silence() {
        let (console, said, time) = lines(&["boot"]);
        console
            .send(Err(std::io::Error::from(
                std::io::ErrorKind::ConnectionReset,
            )))
            .unwrap();
        drop(console);
        let failed = answer(&said, &*time, "SYNC", Duration::from_secs(2), &mut |_| {});
        assert_eq!(
            failed.map_err(|error| error.kind()),
            Err(std::io::ErrorKind::ConnectionReset)
        );
        let (console, said, time) = lines(&[]);
        console
            .send(Err(std::io::Error::from(
                std::io::ErrorKind::ConnectionReset,
            )))
            .unwrap();
        let failed = send(
            &said,
            &*time,
            &mut |_| Ok(()),
            &["SYNC".to_owned()],
            Duration::from_secs(1),
        );
        assert!(failed.is_err(), "a read error is not an unanswered command");
    }

    #[test]
    fn a_peer_answer_ends_at_its_ok_or_err_line() {
        let mut printed = Vec::new();
        let (_console, said, time) = lines(&["@READY", "@ERR n unknown", "@OK SYNC", "later"]);
        let ok = answer(&said, &*time, "SYNC", Duration::from_secs(1), &mut |text| {
            printed.push(text.to_owned())
        })
        .unwrap();
        assert_eq!(ok, Some(true));
        assert_eq!(printed, ["@READY", "@ERR n unknown", "@OK SYNC"]);
        let (_console, said, time) = lines(&["@ERR BURST busy"]);
        let err = answer(&said, &*time, "BURST", Duration::from_secs(1), &mut |_| {}).unwrap();
        assert_eq!(err, Some(false));
        // The board says nothing more: the wait ends at its deadline.
        let (_console, said, time) = lines(&["boot"]);
        time.unanswered();
        let clock: &dyn WaitClock = &*time;
        let start = clock.now();
        let silent = answer(&said, clock, "SYNC", Duration::from_secs(2), &mut |_| {}).unwrap();
        assert_eq!(silent, None);
        assert_eq!(
            clock.now(),
            start.saturating_add(span(Duration::from_secs(2)))
        );
    }

    #[test]
    fn a_console_that_ends_answers_nothing() {
        let (console, said, time) = lines(&["boot"]);
        drop(console);
        let clock: &dyn WaitClock = &*time;
        let start = clock.now();
        let ended = answer(&said, clock, "SYNC", Duration::from_secs(2), &mut |_| {}).unwrap();
        assert_eq!(ended, None);
        assert_eq!(clock.now(), start, "no deadline was waited for");
    }

    #[test]
    fn an_answer_past_its_deadline_is_not_read() {
        let (_console, said, time) = lines(&["@OK SYNC"]);
        let late = answer(&said, &*time, "SYNC", Duration::ZERO, &mut |_| {}).unwrap();
        assert_eq!(late, None);
    }

    #[test]
    fn send_writes_each_command_after_the_previous_answer() {
        let mut written = Vec::new();
        let (_console, said, time) = lines(&["@READY", "@OK SYNC", "@MODE channel=13", "@OK MODE"]);
        let ended = send(
            &said,
            &*time,
            &mut |bytes| {
                written.extend_from_slice(bytes);
                Ok(())
            },
            &["SYNC".to_owned(), "MODE 13 40- mcs7l".to_owned()],
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(ended, std::process::ExitCode::SUCCESS);
        assert_eq!(written, b"SYNC\nMODE 13 40- mcs7l\n");
    }

    #[test]
    fn send_stops_at_the_first_refusal_or_silence() {
        let mut written = Vec::new();
        let (_console, said, time) = lines(&["@ERR TX invalid"]);
        let refused = send(
            &said,
            &*time,
            &mut |bytes| {
                written.extend_from_slice(bytes);
                Ok(())
            },
            &["TX 1".to_owned(), "SYNC".to_owned()],
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(refused, std::process::ExitCode::FAILURE);
        assert_eq!(written, b"TX 1\n", "nothing after the refusal");
        let (_console, said, time) = lines(&["boot"]);
        time.unanswered();
        let silent = send(
            &said,
            &*time,
            &mut |_| Ok(()),
            &["SYNC".to_owned()],
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(silent, std::process::ExitCode::from(2));
        let (_console, said, time) = lines(&[]);
        assert!(
            send(
                &said,
                &*time,
                &mut |_| Ok(()),
                &["A\nB".to_owned()],
                Duration::ZERO
            )
            .is_err(),
            "one command is one line"
        );
    }

    #[test]
    fn a_reset_names_its_path() {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        struct Wrap {
            #[command(subcommand)]
            command: BoardCommand,
        }
        let parsed = Wrap::try_parse_from(["x", "reset", "chip-b", "--via", "jtag"]).unwrap();
        assert!(matches!(
            parsed.command,
            BoardCommand::Reset { via: Via::Jtag, .. }
        ));
        assert!(Wrap::try_parse_from(["x", "reset", "chip-b", "--via", "en"]).is_err());
        for via in ["rts", "jtag", "download", "power"] {
            assert!(
                Wrap::try_parse_from(["x", "reset", "chip-b", "--via", via]).is_ok(),
                "{via}"
            );
        }
        assert_eq!(4, <Via as clap::ValueEnum>::value_variants().len());
        assert!(Wrap::try_parse_from(["x", "reset", "chip-b", "--download"]).is_err());
    }
}
