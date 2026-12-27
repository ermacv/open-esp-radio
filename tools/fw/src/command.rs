//! The commands of `cargo fw`, called by its thin binary (`tools/fw`).

use std::{
    io::Write as _,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant, SystemTime},
};

use oer_board_host_link::{Heard, Held, Naming, REOPENED, Voice};
use oer_lab_model as stand;

use oer_lab_client::client::{Client, Running};
use oer_lab_client::protocol::{LeaseRequest, Operation};
use oer_lab_records::claims::Claim;
use oer_os_process::deadline::Deadline;

use crate::{
    console::{Followed, Opened, REOPENS, Stops, chunks, left},
    image::{self, WhenBroken},
    monitor::Monitor,
    tables::{Tables, by_name},
};
use oer_build_image_build::Result;
use oer_build_image_bundle::ImageBundle;

/// The chips whose boards this tool resets and writes. Another chip's board
/// is only listed: its reset lines may mean something else (an ESP32-C5's
/// RTS reset enters its download mode).
const SUPPORTED_CHIPS: [&str; 1] = [image::CHIP];

/// The marker an image prints with its verdict.
const RESULT_MARKER: &str = "OER-RESULT: ";

/// How long a console says nothing before the lines are shown that wait for their image.
const QUIET: Duration = Duration::from_secs(1);

/// The repository this tool runs in.
pub fn root() -> Result<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    Ok(std::fs::canonicalize(manifest.join("../.."))?)
}

/// The stand board `selector` names, which this tool may reset and write.
fn board(selector: &str) -> Result<stand::Board> {
    let path = stand::path()?;
    let stand = stand::Stand::load(&oer_os_files::Host, &path)?;
    let board = stand.board(selector).cloned().ok_or_else(|| {
        format!(
            "the stand file {} has no board `{selector}`",
            path.display()
        )
    })?;
    if !SUPPORTED_CHIPS.contains(&board.chip.as_str()) {
        return Err(format!(
            "board {} is an {}: this tool resets and writes only {}",
            board.id,
            board.chip,
            SUPPORTED_CHIPS.join(", ")
        )
        .into());
    }
    Ok(board)
}

/// A lease of `board` and the air from the LAB service, which runs every
/// operation on it. A command that ends releases it and fails when the
/// service could not bring the board back to its end state (its ROM's
/// download mode or, for a board without a USB reset, its power off).
fn lease(parent: oer_os_process::Parent, board: &stand::Board) -> Result<Client> {
    let command = std::env::args().collect::<Vec<_>>().join(" ");
    let mut client = Client::open(parent, &command)?;
    client.acquire(
        LeaseRequest {
            owner: oer_lab_client::owner::from_environment()?.to_string(),
            work: command,
            scenarios: Vec::new(),
            run: None,
            // An image's radio works only on its command: the board alone.
            claims: vec![Claim::board(&board.mac)],
            maintenance: None,
            divisible: false,
        },
        &mut |message| eprintln!("fw: {message}"),
    )?;
    Ok(client)
}

/// Write `image`'s `bundle` into `board` through the service, which records
/// the board's receipt, journals the write and starts the image.
fn write_image(
    parent: oer_os_process::Parent,
    root: &Path,
    image: &str,
    bundle: &ImageBundle,
    board: &stand::Board,
    client: &mut Client,
) -> Result<()> {
    eprintln!("fw: writing {image} to {}", board.id);
    let git =
        |arguments: &[&str]| oer_build_repository_checkout::git::text(parent, root, arguments).ok();
    let written = client.run(
        Operation::Flash {
            board: board.mac.clone(),
            bundle: bundle.directory().display().to_string(),
            image: oer_lab_records::journal::ImageIdentity {
                name: image.to_owned(),
                sha256: String::new(),
                commit: git(&["rev-parse", "HEAD"]),
                dirty: git(&["status", "--porcelain"]).map(|status| !status.is_empty()),
                origin: std::env::args().collect::<Vec<_>>().join(" "),
            },
            owner: oer_lab_client::owner::from_environment()?.to_string(),
            skip_carried: false,
        },
        &mut std::io::sink(),
        None,
    )?;
    let segments = written
        .pointer("/receipt/segments")
        .and_then(serde_json::Value::as_array)
        .ok_or("the service returned no receipt")?;
    for segment in segments {
        eprintln!(
            "fw:   {:<16} {:#08x} {:>8} bytes",
            segment["description"].as_str().unwrap_or("?"),
            segment["offset"].as_u64().unwrap_or_default(),
            segment["bytes"].as_u64().unwrap_or_default()
        );
    }
    Ok(())
}

/// The console operation of `board`, with a reset into its image where `reset`.
fn console(
    client: &mut Client,
    board: &stand::Board,
    reset: bool,
) -> std::result::Result<Running, String> {
    client.start(Operation::Console {
        board: board.mac.clone(),
        reset,
    })
}

/// What `board`'s console gives, followed over the resets that take its USB away; opened first
/// with a reset into its image where `reset`.
fn follow(
    client: &mut Client,
    board: &stand::Board,
    reset: bool,
) -> Result<Followed<Stops, impl FnMut() -> Opened<Stops>>> {
    let first = chunks(console(client, board, reset)?);
    Ok(Followed::new(first, REOPENS, move || {
        console(client, board, false).map(chunks)
    }))
}

/// An image's verdict.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Verdict {
    Pass,
    Fail,
}

/// The verdict a console line announces.
fn verdict(line: &str) -> Option<Verdict> {
    let rest = &line[line.find(RESULT_MARKER)? + RESULT_MARKER.len()..];
    match rest.split_whitespace().next()? {
        "pass" => Some(Verdict::Pass),
        "fail" => Some(Verdict::Fail),
        _ => None,
    }
}

/// The verdict of a line that a board said. In a line of an image it stands first, or none does:
/// the message of a panic, which the next start tells, may hold the marker too.
fn heard_verdict(heard: &Heard, held: &Held<'_, '_>) -> Option<Verdict> {
    match heard.words(held) {
        (Voice::Text, text) => verdict(&text),
        (Voice::Line, text) if text.starts_with(RESULT_MARKER) => verdict(&text),
        (Voice::Line | Voice::Reader, _) => None,
    }
}

/// `YYYYMMDDTHHMMSSZ` of `time`.
fn timestamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    // Gregorian dates repeat every 400 years. Reduce into jiff's supported
    // range without narrowing the existing u64 timestamp domain.
    const CYCLE_SECONDS: u64 = 146_097 * 86_400;
    let cycles = seconds / CYCLE_SECONDS;
    let within_cycle = (seconds % CYCLE_SECONDS) as i64;
    let date = jiff::Timestamp::from_second(within_cycle)
        .expect("a 400-year cycle from 1970 fits jiff's timestamp range")
        .to_zoned(jiff::tz::TimeZone::UTC);
    let year = date.year() as u64 + cycles * 400;
    format!(
        "{year:04}{:02}{:02}T{:02}{:02}{:02}Z",
        date.month(),
        date.day(),
        date.hour(),
        date.minute(),
        date.second()
    )
}

pub fn run(
    parent: oer_os_process::Parent,
    root: &Path,
    image: &str,
    selector: &str,
    timeout: Duration,
    broken: WhenBroken,
    choice: &image::Choice,
) -> Result<ExitCode> {
    let board = board(selector)?;
    // Before the board is leased: a broken check ends the command here.
    let image::Built { bundle, report } = image::build(parent, root, image, broken, None, choice)?;
    let told = told(broken, image, Some(&report));
    let mut client = lease(parent, &board)?;
    write_image(parent, root, image, &bundle, &board, &mut client)?;
    if oer_build_image_build::console::of_image(parent, root, image)?
        == oer_build_image_build::console::Console::Hil
    {
        let code = hil_run(image, &board, client, &bundle, timeout)?;
        eprintln!("fw: ran {image}{told}");
        return Ok(code);
    }
    let run = root
        .join("target/fw/runs")
        .join(format!("{}-{image}", timestamp(SystemTime::now())));
    std::fs::create_dir_all(&run)?;
    let log_path = run.join("log.txt");
    let mut log = std::fs::File::create(&log_path)?;
    let mut raw_log = std::fs::File::create(run.join("console.raw.txt"))?;
    let tables = Tables::of_bundle(&bundle)?;
    let shown = tables.shown()?;
    let held = Held {
        texts: &by_name(&shown),
        looked: &tables.looked,
        functions: &tables.functions,
    };
    let mut reader = Monitor::new(None);
    let mut console = follow(&mut client, &board, true)?;
    eprintln!(
        "fw: {} reset into {image}; reading its console for {}s",
        board.id,
        timeout.as_secs()
    );
    let deadline = Deadline::after(Instant::now(), timeout);
    let mut flaws = 0_usize;
    let mut verdict = None;
    while verdict.is_none() {
        let ended = deadline.has_passed(Instant::now());
        let heard = if ended {
            reader.end()
        } else {
            match console.next(left(&deadline).min(QUIET))? {
                Some(octets) => {
                    raw_log.write_all(&octets)?;
                    reader.take(&octets).lines
                }
                None => reader.quiet(),
            }
        };
        for heard in heard {
            let text = heard.show(&held);
            println!("{text}");
            writeln!(log, "{text}")?;
            flaws = flaws.saturating_add(usize::from(heard.is_a_flaw()));
            verdict = heard_verdict(&heard, &held);
            if verdict.is_some() {
                break;
            }
        }
        if ended {
            break;
        }
    }
    drop(console);
    eprintln!("fw: log {}", log_path.display());
    let code = match verdict {
        // What did not come may be the end of the start before.
        Some(Verdict::Pass) if flaws > 0 => {
            eprintln!("fw: the console lost something {flaws} times before the verdict");
            ExitCode::from(1)
        }
        Some(Verdict::Pass) => ExitCode::SUCCESS,
        Some(Verdict::Fail) => ExitCode::from(1),
        None => {
            eprintln!("fw: no {RESULT_MARKER}line within {}s", timeout.as_secs());
            ExitCode::from(2)
        }
    };
    let code = end_lease(&mut client, code);
    let last = format!("fw: ran {image}{told}");
    writeln!(log, "{last}")?;
    eprintln!("{last}");
    Ok(code)
}

/// The end of a command's last line about `image`, whose record is `report`
/// ([`WhenBroken::told`]).
fn told(
    broken: WhenBroken,
    image: &str,
    report: Option<&oer_build_image_report::Report>,
) -> String {
    let checks = report
        .iter()
        .flat_map(|report| report.analysis.broken())
        .map(|gate| gate.check.as_str())
        .collect();
    broken.told([(image, checks)])
}

/// End the lease after its work answered `code`: the end is reported
/// beside the work's result, and the code is the work's unless the work
/// passed and the end did not
/// ([`oer_lab_client::client::Ended::exit_code`]).
fn end_lease(client: &mut Client, code: ExitCode) -> ExitCode {
    let ended = client.release();
    if let Some(report) = ended.report() {
        eprintln!("fw: {report}");
    }
    ended.exit_code(code)
}

/// Print what the device said on `link` beside its answers.
fn print_notes(link: &oer_board_host_link::Link, held: &Held<'_, '_>) {
    let mut naming = Naming::default();
    let mut lines = Vec::new();
    for noted in link.take_notes().said {
        naming.take(noted, &mut lines);
    }
    naming.settle(&mut lines);
    for heard in lines {
        println!("{}", heard.show(held));
    }
}

/// `run` of an image whose console speaks over the host link: it prints no
/// `OER-RESULT:`, its verdict is its scenario's (`cargo hil run`). The board
/// is reset into the image and its link opened; the exit says only whether
/// the built image booted and said Hello within `timeout` (0), or not (2).
fn hil_run(
    image: &str,
    board: &stand::Board,
    mut client: Client,
    bundle: &oer_build_image_bundle::ImageBundle,
    timeout: Duration,
) -> Result<ExitCode> {
    let expected = bundle
        .staged
        .as_ref()
        .map(|staged| staged.runtime_crc32)
        .ok_or("the image is not staged: it has no identity to check")?;
    let tables = Tables::of_bundle(bundle)?;
    let shown = tables.shown()?;
    let held = Held {
        texts: &by_name(&shown),
        looked: &tables.looked,
        functions: &tables.functions,
    };
    let mut open = |reset| -> Result<oer_board_host_link::Link> {
        let line = oer_lab_client::line::bridge(console(&mut client, board, reset)?)?;
        Ok(oer_board_host_link::Link::start(
            Box::new(line),
            std::sync::Arc::new(oer_os_clock::HostClock::new()),
        )?)
    };
    let deadline = Deadline::after(Instant::now(), timeout);
    let mut link = open(true)?;
    eprintln!(
        "fw: {} reset into {image}, which speaks over the host link: waiting {}s for its Hello; \
         its verdict is its scenario's (`cargo hil run`)",
        board.id,
        timeout.as_secs()
    );
    // A start may begin with the reset of the whole chip that the program before it asked for,
    // whatever image that was: the line closes, and the board is back on USB soon after.
    let mut openings = 0..REOPENS.openings;
    let booted = loop {
        let booted = link.boot(left(&deadline));
        let closed = matches!(booted, Err(oer_board_host_link::LinkError::Transport(_)));
        if !closed || openings.next().is_none() || deadline.has_passed(Instant::now()) {
            break booted;
        }
        print_notes(&link, &held);
        eprintln!("fw: the console closed; waiting for the board");
        std::thread::sleep(REOPENS.pause);
        link = open(false)?;
    };
    print_notes(&link, &held);
    drop(link);
    let code = match booted {
        Ok(boot) if boot.hello.image == expected => {
            println!(
                "fw: boot {:016x} of {image} said Hello (image {expected:08x})",
                boot.boot_id
            );
            ExitCode::SUCCESS
        }
        Ok(boot) => {
            eprintln!(
                "fw: the board runs image {:08x}, not the built {expected:08x}",
                boot.hello.image
            );
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("fw: no Hello within {}s: {error}", timeout.as_secs());
            ExitCode::from(2)
        }
    };
    Ok(end_lease(&mut client, code))
}

/// Print `selector`'s console, after a reset into its flashed image when
/// `start`, until the command is stopped. Without `start` it shows what the
/// board runs now: in its ROM's download mode, unless an enclosing lease
/// started an image.
/// What `monitor` shows a board's lines by.
pub struct Watched {
    /// The board is reset into its flashed image first.
    pub start: bool,
    /// The image that runs on it: its texts are its bundle's.
    pub image: Option<String>,
    /// A file with the texts of an image, of another build too.
    pub texts: Option<std::path::PathBuf>,
    /// What each lane is asked to let through.
    pub least: Option<oer_protocols_host_link_wire::Level>,
}

pub fn monitor(
    parent: oer_os_process::Parent,
    root: &Path,
    selector: &str,
    watched: &Watched,
) -> Result<()> {
    let board = board(selector)?;
    let tables = Tables::of(root, watched.image.as_deref(), watched.texts.clone())?;
    let shown = tables.shown()?;
    let held = Held {
        texts: &by_name(&shown),
        looked: &tables.looked,
        functions: &tables.functions,
    };

    let mut client = lease(parent, &board)?;
    let first = chunks(console(&mut client, &board, watched.start)?);
    let mut console = Followed::new(first, REOPENS, || {
        console(&mut client, &board, false).map(chunks)
    });
    eprintln!("fw: console of {}", board.id);
    let mut monitor = Monitor::new(watched.least);
    // Whoever names an image or a level knows that the board speaks the link: a program whose
    // log waits to be asked says nothing before.
    let joins = watched.image.is_some() || watched.least.is_some();
    let mut asks: Vec<_> = joins.then(|| monitor.join()).into_iter().collect();
    loop {
        for ask in asks.drain(..) {
            if let Some(board) = console.held() {
                board.send(&ask)?;
            }
        }
        let lines = match console.next(QUIET)? {
            Some(octets) => {
                let told = monitor.take(&octets);
                asks = told.asks;
                if joins && octets == REOPENED {
                    asks.push(monitor.join());
                }
                told.lines
            }
            None => monitor.quiet(),
        };
        for heard in lines {
            println!("{}", heard.show(&held));
        }
    }
}

pub fn list_boards(parent: oer_os_process::Parent) -> Result<()> {
    let boards = Client::open(parent, "cargo fw boards")?.inventory()?;
    println!(
        "{:<10} {:<18} {:<14} {:<13} {:<16} POWER-CYCLE",
        "BOARD", "MAC", "USB", "TTY", "HUB PORT"
    );
    for board in boards {
        if let Some(warning) = &board.warning {
            eprintln!("warning: {warning}");
        }
        println!(
            "{:<10} {:<18} {:<14} {:<13} {:<16} {}",
            board.id.as_deref().unwrap_or("-"),
            board.mac,
            board.location,
            board.tty.as_deref().unwrap_or("-"),
            board.hub_port.as_deref().unwrap_or("-"),
            match &board.power {
                Ok(()) => "yes".to_owned(),
                Err(why) => format!("no: {why}"),
            }
        );
    }
    Ok(())
}

pub fn power_cycle(parent: oer_os_process::Parent, selector: &str) -> Result<ExitCode> {
    let board = board(selector)?;
    let mut client = lease(parent, &board)?;
    eprintln!("fw: power-cycling {} through its hub port", board.id);
    let after = client.run(
        Operation::PowerCycle {
            board: board.mac.clone(),
        },
        &mut std::io::sink(),
        None,
    )?;
    eprintln!("fw: {} is back after {after} ms", board.id);
    Ok(end_lease(&mut client, ExitCode::SUCCESS))
}

pub fn build(
    parent: oer_os_process::Parent,
    root: &Path,
    image_name: &str,
    binary: Option<&str>,
    broken: WhenBroken,
    choice: &image::Choice,
) -> Result<()> {
    let image::Built { bundle, report } =
        image::build(parent, root, image_name, broken, binary, choice)?;
    for segment in bundle.segments() {
        eprintln!(
            "fw:   {:<16} {:#08x} {}",
            segment.description,
            segment.offset,
            segment.file.display()
        );
    }
    eprintln!(
        "fw: built {}{}",
        bundle.directory.display(),
        told(broken, image_name, Some(&report))
    );
    Ok(())
}

/// `cargo fw flash IMAGE --board BOARD`.
///
/// The board runs the image until the lease ends; then the service parks it
/// in its ROM's download mode. `cargo fw monitor --start` runs it again.
pub fn flash_image(
    parent: oer_os_process::Parent,
    root: &Path,
    image_name: &str,
    selector: &str,
    broken: WhenBroken,
    layout_seed: Option<NonZeroU32>,
) -> Result<ExitCode> {
    let board = board(selector)?;
    if let Some(seed) = layout_seed {
        crate::idf::refuse_seed(&oer_os_files::Host, root, image_name, seed)?;
    }
    // An ESP-IDF build may take minutes: before the board is held.
    // It has no record of checks: ours are not made of it.
    let (bundle, report) = match (crate::idf::bundle(parent, root, image_name)?, broken) {
        (Some(bundle), WhenBroken::Refused) => (bundle, None),
        (Some(_), WhenBroken::Named) => {
            return Err(format!(
                "--diagnostic is for the probes alone, and `{image_name}` is an ESP-IDF image"
            )
            .into());
        }
        (None, _) => {
            let (bundle, report) =
                image::held(&oer_os_files::Host, root, image_name, broken, layout_seed)?;
            (bundle, Some(report))
        }
    };
    let mut client = lease(parent, &board)?;
    write_image(parent, root, image_name, &bundle, &board, &mut client)?;
    let code = end_lease(&mut client, ExitCode::SUCCESS);
    eprintln!(
        "fw: wrote {image_name}{}",
        told(broken, image_name, report.as_ref())
    );
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_are_read_from_the_marker() {
        assert_eq!(verdict("OER-RESULT: pass example"), Some(Verdict::Pass));
        assert_eq!(
            verdict("[boot] OER-RESULT: fail reason=x"),
            Some(Verdict::Fail)
        );
        assert_eq!(verdict("OER-RESULT: maybe"), None);
        assert_eq!(verdict("ESP-ROM:abc"), None);
    }

    /// The verdict of the line `format` of an image, with the octets `values`.
    fn of_a_line(format: &str, values: &[u8]) -> Option<Verdict> {
        use oer_protocols_host_link_line::{Description, Entry, Texts};
        use oer_protocols_host_link_wire::{
            Head, Lane, Level, Log, PLACE, Sent, Stage, Stamp, Table, Text, Turn, write_sent,
        };
        let sent = [
            Sent::Stage(Stage::Program {
                turn: Turn::First,
                table: Table(9),
                bootstrap: None,
            }),
            Sent::Log(Log {
                lane: Lane(0),
                at: Stamp(1),
                text: Text::placed(1),
                values,
            }),
        ];
        let octets: Vec<u8> = (0..)
            .zip(&sent)
            .flat_map(|(number, sent)| {
                let mut place = [0; PLACE];
                let head = Head { start: 1, number };
                write_sent(&mut place, head, sent).unwrap().to_vec()
            })
            .collect();
        let line = Entry::Line(Description {
            level: Level::Info,
            file: "src/main.rs",
            line: 1,
            format,
        });
        let entries = [(Text::placed(1), line)];
        let held = Held {
            texts: &[Texts {
                name: Table(9),
                entries: &entries,
            }],
            looked: "a/texts.json",
            functions: &[],
        };
        let lines = Monitor::new(None).take(&octets).lines;
        assert_eq!(lines.len(), 1);
        heard_verdict(&lines[0], &held)
    }

    #[test]
    fn a_panic_s_message_is_no_verdict_and_a_line_of_the_image_is() {
        // Octets: their kind, and how many they are.
        let message = [&[13, 16][..], b"OER-RESULT: pass"].concat();
        assert_eq!(of_a_line("start ended by a panic: {}", &message), None);
        assert_eq!(
            of_a_line("OER-RESULT: pass example", &[]),
            Some(Verdict::Pass)
        );
    }

    #[test]
    fn timestamps() {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_792_281_600 + 3_723);
        assert_eq!(timestamp(time), "20261018T010203Z");
        assert_eq!(timestamp(SystemTime::UNIX_EPOCH), "19700101T000000Z");
    }
}

#[cfg(test)]
mod library_tests {
    use super::*;
    #[test]
    fn timestamps_keep_the_compact_utc_format_and_pre_epoch_clamp() {
        use std::time::Duration;
        for (seconds, expected) in [
            (0, "19700101T000000Z"),
            (86_399, "19700101T235959Z"),
            (951_782_400, "20000229T000000Z"),
            (253_402_300_800, "100000101T000000Z"),
        ] {
            assert_eq!(
                timestamp(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
                expected
            );
        }
        assert_eq!(
            timestamp(SystemTime::UNIX_EPOCH - Duration::from_secs(1)),
            "19700101T000000Z"
        );
    }
}
