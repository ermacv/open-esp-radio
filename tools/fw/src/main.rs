//! `cargo fw`: build, flash and run the staged images of `examples`, `hil/images` and `hil/probes` on
//! a board (README.md). This binary parses the
//! command line; its modules hold the commands, over the image pipeline
//! (`oer-build-image-build`) and the way to a board (`oer-lab-access`).
#![expect(clippy::string_slice, reason = "the sites are the host line's debt")]
#![expect(
    clippy::cast_possible_wrap,
    reason = "the sites are the host line's debt"
)]
#![expect(clippy::cast_sign_loss, reason = "the sites are the host line's debt")]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::expect_used,
    reason = "the sites are the host line's debt"
)]
#![forbid(unsafe_code)]

use std::{num::NonZeroU32, process::ExitCode, time::Duration};

use clap::{CommandFactory as _, Parser, Subcommand};
mod command;
mod console;
mod idf;
mod image;
mod monitor;
mod replay;
mod tables;

use oer_build_image_build::probe;

#[derive(Parser)]
#[command(about = "Build, flash and run staged firmware images on a board")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// `--level`: an image's optimisation level by name.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
enum LevelArg {
    Size,
    Speed,
}

impl From<LevelArg> for oer_build_image_build::Level {
    fn from(level: LevelArg) -> Self {
        match level {
            LevelArg::Size => Self::Size,
            LevelArg::Speed => Self::Speed,
        }
    }
}

/// How much a line of a log matters: each lets the ones before it through too.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum Severity {
    Error,
    Warn,
    Info,
    Debug,
}

impl From<Severity> for oer_protocols_host_link_wire::Level {
    fn from(level: Severity) -> Self {
        match level {
            Severity::Error => Self::Error,
            Severity::Warn => Self::Warn,
            Severity::Info => Self::Info,
            Severity::Debug => Self::Debug,
        }
    }
}

/// The way to a board.
#[derive(clap::Args, Clone, Copy, Debug)]
struct By {
    /// Go to the board itself, past the laboratory's service of this computer, which does not see it then. A
    /// board that somebody uses is refused.
    #[arg(long)]
    direct: bool,
}

impl From<By> for oer_lab_access::Asked {
    fn from(by: By) -> Self {
        match by.direct {
            true => Self::Direct,
            false => Self::Nothing,
        }
    }
}

/// Which board, and the way to it.
#[derive(clap::Args, Clone, Debug)]
struct At {
    /// The board: its MAC, its port, or its name in the stand file; `any` is the first that comes free. The only one
    /// that fits needs no name.
    #[arg(long)]
    board: Option<String>,
    #[command(flatten)]
    by: By,
}

#[derive(Subcommand)]
enum Command {
    /// Show a kept console again, as `run` and `monitor` showed it; no board I/O.
    DecodeConsole {
        console: std::path::PathBuf,
        /// The image that spoke, as `build` names it: its texts are its bundle's.
        #[arg(long)]
        image: Option<String>,
        /// The `texts.json` of an image of another build.
        #[arg(long)]
        texts: Option<std::path::PathBuf>,
    },
    /// Build an image, named by its directory in examples/, hil/images/ or
    /// hil/probes/, into target/fw/<image>/.
    Build {
        image: String,
        /// Select another binary of the image package.
        #[arg(long)]
        bin: Option<String>,
        /// Name the checks that the image breaks, and refuse it for none: a probe's alone.
        #[arg(long)]
        diagnostic: bool,
        /// Cargo features of the image package, comma-separated or repeated.
        #[arg(long, value_delimiter = ',')]
        features: Vec<String>,
        /// Build without the image package's default features.
        #[arg(long)]
        no_default_features: bool,
        /// What the code is optimised for: `size` (the product's, the
        /// default) or `speed` (level 3), into target/fw/speed/<image>/.
        #[arg(long, value_enum, default_value_t = LevelArg::Size)]
        level: LevelArg,
        /// Shuffle the ordinary code and read-only data by this number, from
        /// 1 up: another placement of the same source, into layout-<number>/
        /// of its level's directory.
        #[arg(long, value_name = "NUMBER")]
        layout_seed: Option<NonZeroU32>,
    },
    /// Print the `--cfg` flags of the instrumentation a build of `package`
    /// compiles, as the image pipeline sets them; builds nothing.
    Cfgs {
        package: String,
        /// Cargo features of the image package, comma-separated or repeated.
        #[arg(long, value_delimiter = ',')]
        features: Vec<String>,
        /// Without the image package's default features.
        #[arg(long)]
        no_default_features: bool,
    },
    /// Compare the memory of the image records (report.json) in two output
    /// directories; builds nothing.
    /// Exit 0 for same/report, 1 for incompatible provenance or unreadable input.
    Sizes {
        base: std::path::PathBuf,
        head: std::path::PathBuf,
        /// Compare a new composition against the sum of BASE and these images.
        /// Allows different recipes; compiler, target and profile must agree.
        #[arg(long = "add-base")]
        additional: Vec<std::path::PathBuf>,
    },
    /// Compare two image records: memory, stacks and their deepest chains,
    /// the interrupt table, the gates, the futures of at least 1 024 bytes
    /// that grew, came or went, and the panic sites, indirect sites,
    /// repeated copies and values copied in a poll that came and went; the
    /// steps' times as figures.
    /// Each side is a record (report.json) or an image's output directory.
    /// Prints text, or with `--html` a page with both columns; keeps
    /// nothing. Exit 0 when compared, 1 for unreadable input.
    Compare {
        base: std::path::PathBuf,
        head: std::path::PathBuf,
        /// Print the comparison as one self-contained page.
        #[arg(long)]
        html: bool,
    },
    /// Build a probe image of hil/probes (a package named
    /// `oer-hil-probes-<chip>-…`) with `cfg(oer_probe)` into
    /// target/fw-probe/ and print its path.
    Probe {
        package: String,
        /// Parallel cargo jobs.
        #[arg(long)]
        jobs: Option<usize>,
    },
    /// Write a built image into a board's flash and start it; it runs on behind
    /// the command. An
    /// image of the ESP-IDF catalog is built first where its build is not current.
    Flash {
        image: String,
        #[command(flatten)]
        at: At,
        /// Write a probe that breaks a check: the last line names it.
        #[arg(long)]
        diagnostic: bool,
        /// The image that `build` made with this seed.
        #[arg(long, value_name = "NUMBER")]
        layout_seed: Option<NonZeroU32>,
    },
    /// Build and flash an image, then read the board's console until its
    /// `OER-RESULT:` line: exit 0 on pass, 1 on fail, 2 on a timeout.
    Run {
        image: String,
        #[command(flatten)]
        at: At,
        /// How long to wait for the result, such as `30s` or `2m`; the
        /// default is 30 s.
        #[arg(long, value_parser = oer_host_os_command_line::duration)]
        timeout: Option<Duration>,
        /// Run a probe that breaks a check: the last line names it.
        #[arg(long)]
        diagnostic: bool,
        /// Cargo features of the image package, comma-separated or repeated.
        #[arg(long, value_delimiter = ',')]
        features: Vec<String>,
        /// Build without the image package's default features.
        #[arg(long)]
        no_default_features: bool,
        /// Shuffle the ordinary code and read-only data by this number, from
        /// 1 up: another placement of the same source, as `build` does.
        #[arg(long, value_name = "NUMBER")]
        layout_seed: Option<NonZeroU32>,
    },
    /// Print a board's console without resetting it, a board of any chip, or after a
    /// reset into its flashed image with `--start`. The lines of a program's log are text by the table of
    /// the image that is named; without it they are numbers.
    Monitor {
        /// The image that runs on the board, as `build` names it.
        image: Option<String>,
        /// The `texts.json` of an image of another build.
        #[arg(long)]
        texts: Option<std::path::PathBuf>,
        /// Ask every lane of the program to let its lines through down to this level.
        #[arg(long, value_enum)]
        level: Option<Severity>,
        #[command(flatten)]
        at: At,
        /// Reset the board into its flashed image first.
        #[arg(long)]
        start: bool,
        /// How long, such as `10s` or `2m`; until it is stopped without it.
        #[arg(long = "for", value_name = "TIME", value_parser = oer_host_os_command_line::duration)]
        within: Option<Duration>,
        /// End at the first line with this text; exit 1 when none came.
        #[arg(long, value_name = "TEXT")]
        until: Option<String>,
    },
    /// Start a board's flashed image again, by a reset over its USB.
    Reset {
        #[command(flatten)]
        at: At,
    },
    /// List the attached boards. None is reset for it: a chip that nobody asked
    /// yet is `?`.
    Boards {
        #[command(flatten)]
        by: By,
    },
    /// The catalog of tracked ESP-IDF firmware: the stand's peers and the
    /// vendor references, built against the pinned ESP-IDF.
    Idf {
        #[command(subcommand)]
        command: IdfCommand,
    },
}

#[derive(Subcommand)]
enum IdfCommand {
    /// Every catalog image: its chip, project and last build.
    List,
    /// Build one catalog image and print its digest and file.
    Build { image: String },
}

fn main() -> oer_host_os_process::stub::Role<ExitCode> {
    // The heap's limit, first: a program the stub starts runs without it.
    if let Err(error) = oer_host_os_process::heap::limit(oer_host_os_process::heap::TOOL_DATA_BYTES)
    {
        eprintln!("error: the heap's limit: {error}");
        return oer_host_os_process::stub::Role::Tool(ExitCode::FAILURE);
    }
    oer_host_os_process::route(tool)
}

fn tool(parent: oer_host_os_process::Parent) -> ExitCode {
    if oer_host_os_command_line::requested() {
        let tree = oer_host_os_command_line::command_tree(&Cli::command(), &[String::from("fw")]);
        return match oer_host_os_command_line::json(&tree) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("fw: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let cli = Cli::parse();
    let result = (|| -> oer_build_image_build::Result<ExitCode> {
        let root = command::root()?;
        match cli.command {
            Command::DecodeConsole {
                console,
                image,
                texts,
            } => {
                let tables = tables::Tables::of(&root, image.as_deref(), texts)?;
                let shown = tables.shown()?;
                let held = oer_board_host_link::Held {
                    texts: &tables::by_name(&shown),
                    looked: &tables.looked,
                    functions: &tables.functions,
                };
                replay::file(&console, &held)?;
            }
            Command::Build {
                image,
                bin,
                diagnostic,
                features,
                no_default_features,
                level,
                layout_seed,
            } => command::build(
                parent,
                &root,
                &image,
                bin.as_deref(),
                image::WhenBroken::by_flag(diagnostic),
                &image::Choice {
                    features,
                    default_features: !no_default_features,
                    level: level.into(),
                    layout_seed,
                },
            )?,
            Command::Sizes {
                base,
                head,
                additional,
            } => {
                let result = if additional.is_empty() {
                    oer_build_image_build::sizes::compare_directories(
                        &oer_host_os_files::Host,
                        &base,
                        &head,
                    )?
                } else {
                    oer_build_image_build::sizes::compare_composition(&base, &additional, &head)?
                };
                print!("{}", result.output);
                return Ok(ExitCode::SUCCESS);
            }
            Command::Compare { base, head, html } => {
                let read = |path: &std::path::Path| {
                    let path = if path.is_dir() {
                        path.join(oer_build_image_report::FILE)
                    } else {
                        path.to_path_buf()
                    };
                    std::fs::read(&path)
                        .map_err(|error| format!("{}: {error}", path.display()))
                        .and_then(|bytes| {
                            oer_build_image_report::Report::from_bytes(&bytes)
                                .map_err(|error| format!("{}: {error}", path.display()))
                        })
                };
                let (base, head) = (read(&base)?, read(&head)?);
                let comparison = oer_build_image_report::compare::compare(&base, &head);
                if html {
                    print!("{}", comparison.page(&base, &head));
                } else {
                    print!("{}", comparison.render(&base, &head));
                }
                return Ok(ExitCode::SUCCESS);
            }
            Command::Cfgs {
                package,
                features,
                no_default_features,
            } => {
                let classes = oer_build_image_build::instrumentation::Instrumentation::of_build(
                    parent,
                    &root,
                    &package,
                    &features,
                    !no_default_features,
                )?;
                println!("{}", classes.rustflags().collect::<Vec<_>>().join(" "));
            }
            Command::Probe { package, jobs } => {
                println!("{}", probe::build(parent, &root, &package, jobs)?.display());
            }
            Command::Flash {
                image,
                at,
                diagnostic,
                layout_seed,
            } => {
                return command::flash_image(
                    parent,
                    (
                        &command::way(parent, &root, at.by.into())?,
                        at.board.as_deref(),
                    ),
                    &root,
                    &image,
                    image::WhenBroken::by_flag(diagnostic),
                    layout_seed,
                );
            }
            Command::Run {
                image,
                at,
                timeout,
                diagnostic,
                features,
                no_default_features,
                layout_seed,
            } => {
                let timeout = timeout.unwrap_or(Duration::from_secs(30));
                return command::run(
                    parent,
                    (
                        &command::way(parent, &root, at.by.into())?,
                        at.board.as_deref(),
                    ),
                    &root,
                    &image,
                    timeout,
                    image::WhenBroken::by_flag(diagnostic),
                    // A board runs the product's level.
                    &image::Choice {
                        features,
                        default_features: !no_default_features,
                        level: oer_build_image_build::Level::Size,
                        layout_seed,
                    },
                );
            }
            Command::Monitor {
                image,
                texts,
                level,
                at,
                start,
                within,
                until,
            } => {
                return command::monitor(
                    &command::way(parent, &root, at.by.into())?,
                    &root,
                    at.board.as_deref(),
                    &command::Watched {
                        start,
                        image,
                        texts,
                        least: level.map(Severity::into),
                        within,
                        until,
                    },
                );
            }
            Command::Reset { at } => {
                let way = command::way(parent, &root, at.by.into())?;
                return command::reset(&way, at.board.as_deref());
            }
            Command::Boards { by } => {
                command::list_boards(&command::way(parent, &root, by.into())?)?;
            }
            Command::Idf {
                command: IdfCommand::List,
            } => idf::list(&root)?,
            Command::Idf {
                command: IdfCommand::Build { image },
            } => idf::build(parent, &root, &image)?,
        }
        Ok(ExitCode::SUCCESS)
    })();
    result.unwrap_or_else(|error| {
        eprintln!("fw: {error}");
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> std::result::Result<Cli, clap::Error> {
        Cli::try_parse_from(line.split(' '))
    }
    #[test]
    fn remaining_images_keep_build_flash_and_run_commands() {
        for image in [
            "esp32s31-hart-1",
            "esp32s31-timer-facts",
            "station",
            "esp32s31-port",
        ] {
            assert!(matches!(
                parse(&format!("fw build {image}")).unwrap().command,
                Command::Build { .. }
            ));
            assert!(matches!(
                parse(&format!("fw flash {image} --board s31-a"))
                    .unwrap()
                    .command,
                Command::Flash { .. }
            ));
            assert!(matches!(
                parse(&format!("fw run {image} --board s31-a --timeout 90s"))
                    .unwrap()
                    .command,
                Command::Run {
                    timeout: Some(_),
                    ..
                }
            ));
        }
        assert!(matches!(
            parse(
                "fw build esp32s31-port --bin oer-hil-probes-esp32s31-port-hardware --diagnostic"
            )
            .unwrap()
            .command,
            Command::Build {
                bin: Some(_),
                diagnostic: true,
                ..
            }
        ));
        for (line, asked) in [
            ("fw run esp32s31-port --board b", false),
            ("fw run esp32s31-port --board b --diagnostic", true),
            ("fw flash esp32s31-port --board b", false),
            ("fw flash esp32s31-port --board b --diagnostic", true),
        ] {
            match parse(line).unwrap().command {
                Command::Run { diagnostic, .. } | Command::Flash { diagnostic, .. } => {
                    assert_eq!(diagnostic, asked, "{line}");
                }
                _ => panic!("a command of a board"),
            }
        }
        // The level: the product's size by default, speed by its name.
        for (line, level) in [
            ("fw build esp32s31-port", LevelArg::Size),
            ("fw build esp32s31-port --level size", LevelArg::Size),
            ("fw build esp32s31-port --level speed", LevelArg::Speed),
        ] {
            match parse(line).unwrap().command {
                Command::Build { level: parsed, .. } => assert_eq!(parsed, level, "{line}"),
                _ => panic!("a build"),
            }
        }
        assert!(parse("fw build esp32s31-port --level fast").is_err());
        // The seed: none by default, and never zero, which the linker reads
        // as a random one.
        for command in [
            "build example",
            "flash example --board b",
            "run example --board b",
        ] {
            for (option, asked) in [("", None), (" --layout-seed 7", NonZeroU32::new(7))] {
                match parse(&format!("fw {command}{option}")).unwrap().command {
                    Command::Build { layout_seed, .. }
                    | Command::Flash { layout_seed, .. }
                    | Command::Run { layout_seed, .. } => assert_eq!(layout_seed, asked),
                    _ => panic!("a command of an image"),
                }
            }
            for refused in ["0", "-1", "seven", "4294967296"] {
                assert!(parse(&format!("fw {command} --layout-seed {refused}")).is_err());
            }
        }
        assert_eq!(
            oer_build_image_build::Level::from(LevelArg::Speed).profile(),
            "firmware-speed"
        );
        match parse("fw build example --features station,extra --features third")
            .unwrap()
            .command
        {
            Command::Build { features, .. } => assert_eq!(features, ["station", "extra", "third"]),
            _ => panic!("a build"),
        }
        match parse("fw run example --board s31-a --features station")
            .unwrap()
            .command
        {
            Command::Run { features, .. } => assert_eq!(features, ["station"]),
            _ => panic!("a run"),
        }
        match parse("fw build example --no-default-features")
            .unwrap()
            .command
        {
            Command::Build {
                no_default_features,
                features,
                ..
            } => assert!(no_default_features && features.is_empty()),
            _ => panic!("a build"),
        }
        assert!(matches!(
            parse("fw sizes base head").unwrap().command,
            Command::Sizes { .. }
        ));
    }

    #[test]
    fn removed_application_commands_and_options_are_rejected() {
        for line in [
            "fw bluetooth-controller --board s31-a --peer-board c5-a --base-sizes base",
            "fw example ax211",
            "fw example check --console console --observations router",
            "fw router",
            "fw build esp32s31-hart-1 --analysis",
            "fw run radio-root --board s31-a --load-1ms",
            "fw power-cycle --board s31-a",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
    }
    #[test]
    fn a_board_needs_no_name_and_the_way_past_the_service_is_asked_for() {
        let at = |line: &str| match parse(line).unwrap().command {
            Command::Flash { at, .. }
            | Command::Run { at, .. }
            | Command::Monitor { at, .. }
            | Command::Reset { at } => at,
            _ => panic!("a command of a board"),
        };
        for command in ["flash aes", "run aes", "monitor", "monitor aes", "reset"] {
            let plain = at(&format!("fw {command}"));
            assert!(plain.board.is_none() && !plain.by.direct, "{command}");
            let told = at(&format!("fw {command} --direct --board /dev/ttyACM0"));
            assert!(told.board.as_deref() == Some("/dev/ttyACM0") && told.by.direct);
        }
        assert!(matches!(
            parse("fw boards --direct").unwrap().command,
            Command::Boards {
                by: By { direct: true }
            }
        ));
        let Command::Monitor { within, until, .. } = parse("fw monitor --for 10s --until linked")
            .unwrap()
            .command
        else {
            panic!("a monitor");
        };
        assert_eq!(within, Some(Duration::from_secs(10)));
        assert_eq!(until.as_deref(), Some("linked"));
    }

    #[test]
    fn a_timeout_has_its_unit() {
        let run = |timeout| parse(&format!("fw run aes --board s31-a --timeout {timeout}"));
        for (text, seconds) in [("30s", 30), ("2m", 120)] {
            let Command::Run { timeout, .. } = run(text).unwrap().command else {
                panic!("{text} runs no image");
            };
            assert_eq!(timeout, Some(Duration::from_secs(seconds)));
        }
        for text in ["5", "soon", "18446744073709551615m"] {
            assert!(run(text).is_err(), "{text}");
        }
    }
}
