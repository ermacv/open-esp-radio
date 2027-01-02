//! The commands of `cargo fw`, called by its thin binary (`tools/fw`).

use std::{
    io::Write as _,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant, SystemTime},
};

use oer_board_host_link::{Heard, Held, Naming, REOPENED, Voice};
use oer_host_os_process::deadline::Deadline;
use oer_lab_access::{
    self as access, Asked, Program, Start, Uses, Way,
    console::{Stops, line},
};

use crate::{
    console::{Followed, Opened, REOPENS, left},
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

/// The line of this command, as whoever waits for its board reads it.
fn typed() -> String {
    let words = std::env::args().skip(1).collect::<Vec<_>>();
    format!("cargo fw {}", words.join(" "))
}

/// Which way this command goes to a board, chosen as it begins.
pub fn way(parent: oer_host_os_process::Parent, root: &Path, asked: Asked) -> Result<Way> {
    Way::choose(
        Program {
            parent,
            root: root.to_owned(),
            name: "fw",
            command: typed(),
        },
        asked,
    )
}

/// What this tool does to a board that it writes or resets.
const CHANGES: Uses = Uses::Changes(&SUPPORTED_CHIPS);

/// Write `image`'s `bundle` into `board` and start it.
fn write_image(image: &str, bundle: &ImageBundle, held: &access::Held) -> Result<()> {
    eprintln!("fw: writing {image} to {}", held.name());
    for segment in held.write(image, bundle)?.segments {
        eprintln!(
            "fw:   {:<16} {:#08x} {:>8} bytes",
            segment.description, segment.offset, segment.bytes
        );
    }
    Ok(())
}

/// What `held`'s console gives, followed over the resets that take its USB away; opened first as `start` says.
fn follow(
    held: &access::Held,
    start: Start,
) -> Result<Followed<Stops, impl FnMut() -> Opened<Stops>>> {
    let first = held.console(start)?;
    Ok(Followed::new(first, REOPENS, move || {
        held.console(Start::Joins)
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
    parent: oer_host_os_process::Parent,
    (way, named): (&Way, Option<&str>),
    root: &Path,
    image: &str,
    timeout: Duration,
    broken: WhenBroken,
    choice: &image::Choice,
) -> Result<ExitCode> {
    let board = way.board(named, CHANGES)?;
    eprintln!("fw: building {image}, for {}", board.name());
    // Before the board is held: a broken check ends the command here.
    let image::Built {
        console,
        bundle,
        report,
        ..
    } = image::build(parent, root, image, broken, None, choice)?;
    image::print_summary(image, &bundle, &report)?;
    let told = told(broken, image, Some(&report));
    let held_board = way.hold(&board)?;
    write_image(image, &bundle, &held_board)?;
    if console == oer_build_image_build::console::Console::Hil {
        let code = hil_run(image, held_board, &bundle, timeout)?;
        eprintln!("fw: ran {image}{told}");
        return Ok(code);
    }
    let mut kept = Kept::new(root, image)?;
    let tables = Tables::of_bundle(&bundle)?;
    let shown = tables.shown()?;
    let held = Held {
        texts: &by_name(&shown),
        looked: &tables.looked,
        functions: &tables.functions,
    };
    let mut reader = Monitor::new(None);
    eprintln!(
        "fw: starting {image} on {} and reading its console, for {}s at most",
        held_board.name(),
        timeout.as_secs()
    );
    let mut console = follow(&held_board, Start::Resets)?;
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
                    kept.raw.write_all(&octets)?;
                    reader.take(&octets).lines
                }
                None => reader.quiet(),
            }
        };
        for heard in heard {
            let text = heard.show(&held);
            println!("{text}");
            writeln!(kept.log, "{text}")?;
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
    eprintln!("fw: log {}", kept.path.display());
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
    let code = let_go(held_board, code);
    let last = format!("fw: ran {image}{told}");
    writeln!(kept.log, "{last}")?;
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

/// Let `held` go after its work answered `code`: an end that did not go well is told beside the work's result, and
/// the code is the work's unless the work passed.
fn let_go(held: access::Held, code: ExitCode) -> ExitCode {
    let (code, report) = held.end(code);
    if let Some(report) = report {
        eprintln!("fw: {report}");
    }
    code
}

/// What a command heard, kept: the lines as they were shown, and the octets as they came.
struct Kept {
    path: PathBuf,
    log: std::fs::File,
    raw: std::fs::File,
}

impl Kept {
    /// A directory of its own for what `name` says.
    fn new(root: &Path, name: &str) -> Result<Self> {
        let run = root
            .join("target/fw/runs")
            .join(format!("{}-{name}", timestamp(SystemTime::now())));
        std::fs::create_dir_all(&run)?;
        let path = run.join("log.txt");
        Ok(Self {
            log: std::fs::File::create(&path)?,
            raw: std::fs::File::create(run.join("console.raw.txt"))?,
            path,
        })
    }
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
    held_board: access::Held,
    bundle: &ImageBundle,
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
    let open = |start| -> Result<oer_board_host_link::Link> {
        let line = line(held_board.console(start)?)?;
        Ok(oer_board_host_link::Link::start(
            Box::new(line),
            std::sync::Arc::new(oer_host_os_clock::HostClock::new()),
        )?)
    };
    let deadline = Deadline::after(Instant::now(), timeout);
    eprintln!(
        "fw: starting {image} on {}, which speaks over the host link: waiting {}s for its Hello; \
         its verdict is its scenario's (`cargo hil run`)",
        held_board.name(),
        timeout.as_secs()
    );
    let mut link = open(Start::Resets)?;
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
        link = open(Start::Joins)?;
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
    Ok(let_go(held_board, code))
}

/// What `monitor` shows a board's lines by, and until when.
pub struct Watched {
    /// The board is reset into its flashed image first.
    pub start: bool,
    /// The image that runs on it: its texts are its bundle's.
    pub image: Option<String>,
    /// A file with the texts of an image, of another build too.
    pub texts: Option<PathBuf>,
    /// What each lane is asked to let through.
    pub least: Option<oer_protocols_host_link_wire::Level>,
    /// How long it is watched; until the command is stopped without it.
    pub within: Option<Duration>,
    /// The text whose first line ends the watch.
    pub until: Option<String>,
}

/// Show a board's console, after a reset into its image where `watched` says so: until the time or the text that
/// `watched` names, or until the command is stopped. What a bounded watch heard is kept.
///
/// It passes where the text came, or none was asked for.
pub fn monitor(way: &Way, root: &Path, named: Option<&str>, watched: &Watched) -> Result<ExitCode> {
    let (uses, start) = match watched.start {
        true => (CHANGES, Start::Resets),
        false => (Uses::Watches, Start::Joins),
    };
    let board = way.board(named, uses)?;
    let tables = Tables::of(root, watched.image.as_deref(), watched.texts.clone())?;
    let shown = tables.shown()?;
    let held = Held {
        texts: &by_name(&shown),
        looked: &tables.looked,
        functions: &tables.functions,
    };

    let held_board = way.hold(&board)?;
    eprintln!("fw: console of {}", held_board.name());
    let mut console = follow(&held_board, start)?;
    let bounded = watched.within.is_some() || watched.until.is_some();
    let mut kept = match bounded {
        true => Some(Kept::new(root, "monitor")?),
        false => None,
    };
    let deadline = match watched.within {
        Some(within) => Deadline::after(Instant::now(), within),
        None => Deadline::never(),
    };
    let mut monitor = Monitor::new(watched.least);
    // Whoever names an image or a level knows that the board speaks the link: a program whose
    // log waits to be asked says nothing before.
    let joins = watched.image.is_some() || watched.least.is_some();
    let mut asks: Vec<_> = joins.then(|| monitor.join()).into_iter().collect();
    let mut came = false;
    while !came {
        let ended = deadline.has_passed(Instant::now());
        for ask in asks.drain(..) {
            if let Some(board) = console.held() {
                board.send(&ask)?;
            }
        }
        let lines = if ended {
            monitor.end()
        } else {
            match console.next(left(&deadline).min(QUIET))? {
                Some(octets) => {
                    if let Some(kept) = &mut kept {
                        kept.raw.write_all(&octets)?;
                    }
                    let told = monitor.take(&octets);
                    asks = told.asks;
                    if joins && octets == REOPENED {
                        asks.push(monitor.join());
                    }
                    told.lines
                }
                None => monitor.quiet(),
            }
        };
        for heard in lines {
            let text = heard.show(&held);
            println!("{text}");
            if let Some(kept) = &mut kept {
                writeln!(kept.log, "{text}")?;
            }
            came = came || is_last(&text, watched.until.as_deref());
        }
        if ended {
            break;
        }
    }
    drop(console);
    if let Some(kept) = &kept {
        eprintln!("fw: log {}", kept.path.display());
    }
    let code = match &watched.until {
        Some(until) if !came => {
            eprintln!("fw: no line with `{until}` came");
            ExitCode::FAILURE
        }
        Some(_) | None => ExitCode::SUCCESS,
    };
    Ok(let_go(held_board, code))
}

/// Whether `line` ends a watch that waits for `until`.
fn is_last(line: &str, until: Option<&str>) -> bool {
    until.is_some_and(|until| line.contains(until))
}

pub fn list_boards(way: &Way) -> Result<()> {
    println!("{}", access::table(&way.boards()?));
    Ok(())
}

/// Start the image of a board again.
pub fn reset(way: &Way, named: Option<&str>) -> Result<ExitCode> {
    let board = way.board(named, CHANGES)?;
    let held = way.hold(&board)?;
    let said = held.reset(access::Reset::Rts)?;
    println!(
        "fw: {} reset into its image: {}",
        held.name(),
        said.as_deref().unwrap_or("its ROM said no line")
    );
    Ok(let_go(held, ExitCode::SUCCESS))
}

pub fn build(
    parent: oer_host_os_process::Parent,
    root: &Path,
    image_name: &str,
    binary: Option<&str>,
    broken: WhenBroken,
    choice: &image::Choice,
) -> Result<()> {
    let image::Built { bundle, report, .. } =
        image::build(parent, root, image_name, broken, binary, choice)?;
    image::print_tables(&bundle)?;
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

/// `cargo fw flash IMAGE`: the image is written and started, and runs on behind the command.
pub fn flash_image(
    parent: oer_host_os_process::Parent,
    (way, named): (&Way, Option<&str>),
    root: &Path,
    image_name: &str,
    broken: WhenBroken,
    layout_seed: Option<NonZeroU32>,
) -> Result<ExitCode> {
    let board = way.board(named, CHANGES)?;
    if let Some(seed) = layout_seed {
        crate::idf::refuse_seed(&oer_host_os_files::Host, root, image_name, seed)?;
    }
    // An ESP-IDF build may take minutes: before the board is held.
    // It has no record of checks: ours are not made of it.
    let (bundle, report) = match (
        oer_build_image_build::esp_idf::catalog::bundle_of(parent, root, image_name)?,
        broken,
    ) {
        (Some(bundle), WhenBroken::Refused) => (bundle, None),
        (Some(_), WhenBroken::Named) => {
            return Err(format!(
                "--diagnostic is for the probes alone, and `{image_name}` is an ESP-IDF image"
            )
            .into());
        }
        (None, _) => {
            let (bundle, report) = image::held(
                &oer_host_os_files::Host,
                root,
                image_name,
                broken,
                layout_seed,
            )?;
            image::print_summary(image_name, &bundle, &report)?;
            (bundle, Some(report))
        }
    };
    let held = way.hold(&board)?;
    write_image(image_name, &bundle, &held)?;
    let code = let_go(held, ExitCode::SUCCESS);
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
    fn a_watch_ends_at_the_text_that_it_waits_for() {
        assert!(is_last("rst:0x1 (POWERON)", Some("POWERON")));
        assert!(!is_last("rst:0x1 (POWERON)", Some("linked")));
        assert!(!is_last("rst:0x1 (POWERON)", None));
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
