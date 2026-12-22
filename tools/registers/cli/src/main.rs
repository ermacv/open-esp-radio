#![expect(
    clippy::print_stdout,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
use clap::{Parser, Subcommand};
use std::path::PathBuf;
#[derive(Parser)]
#[command(about = "Validate a chip's register model and generate its PAC and linker scripts")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Load a chip's register model and ownership policy
    /// (`chips/<chip>/registers/`) and check every rule.
    Validate {
        #[arg(long)]
        chip: String,
    },
    /// Render the chip's thin PAC (`chips/<chip>/pac/src/generated.rs`) from
    /// its register model and its linker scripts
    /// (`chips/<chip>/platform/layout/linker/`) from its facts; with
    /// `--check`, compare instead of writing. With `--print <dir>`, write
    /// instead into that existing directory what the builds render and
    /// the tree does not hold (`section!`, the zeroed regions, the
    /// bootstrap's entry, the stack coverage), for a review to diff.
    Generate {
        #[arg(long)]
        chip: String,
        #[arg(long, conflicts_with = "print")]
        check: bool,
        #[arg(long, value_name = "DIR")]
        print: Option<PathBuf>,
    },
    /// Check a device's type by itself (`devices/<device>`, as its
    /// crate's recipe reads it); with `--print <dir>`, write its render
    /// into that existing directory for a review to read. A device's
    /// crate renders its type by its recipe: this writes nothing in the
    /// tree.
    Device {
        /// The device's directory below the checkout.
        #[arg(long)]
        path: PathBuf,
        #[arg(long, value_name = "DIR")]
        print: Option<PathBuf>,
    },
    /// Check a unit by itself (`ip/<vendor>/<unit>`, as its block crate's
    /// recipe reads it); with `--print <dir>`, write its render into that
    /// existing directory for a review to read. This writes nothing in the
    /// tree.
    Unit {
        /// The unit's directory below the checkout.
        #[arg(long)]
        path: PathBuf,
        #[arg(long, value_name = "DIR")]
        print: Option<PathBuf>,
    },
    /// Generate Blobray ABI contracts from pinned ESP-IDF headers.
    Signatures {
        #[arg(long)]
        chip: String,
        #[arg(long)]
        idf: PathBuf,
        #[arg(long)]
        sdkconfig: PathBuf,
        #[arg(long)]
        libc_include: Option<PathBuf>,
        #[arg(long, default_value = "clang")]
        clang: std::ffi::OsString,
        #[arg(long)]
        check: bool,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Record the signature tests' compiler trees again with a real
    /// compiler (`tools/registers/generate/src/signatures/fixtures/`).
    SignatureFixtures {
        #[arg(long, default_value = "clang")]
        clang: std::ffi::OsString,
    },
    /// The register checks.
    #[command(subcommand)]
    Check(Check),
}

#[derive(Subcommand)]
enum Check {
    /// Reject vendor uses of absent register bits in every pinned vendor
    /// binary; report violations, unknown bits and corpus limits in
    /// `target/register-inventory/<chip>/report.txt`. Analyzes typed Blobray
    /// records in process.
    Inventory {
        #[arg(long)]
        chip: String,
        /// The report directory, by default `target/register-inventory/<chip>`.
        #[arg(long)]
        output: Option<PathBuf>,
    },
}
fn run(parent: oer_tools_os_process::Parent) -> oer_tools_registers_generate::Result<()> {
    let _signals = oer_tools_os_process::install_signal_handlers()?;
    let ctx = oer_tools_repository_checkout::Checkout::discover("registers")?;
    match Cli::parse().command {
        Command::Validate { chip } => {
            oer_tools_registers_generate::validate(&oer_tools_os_durable::Host, &ctx.root, &chip)?;
            println!("register model of {chip} valid");
        }
        Command::Generate {
            chip,
            print: Some(directory),
            ..
        } => {
            oer_tools_registers_generate::print(&oer_tools_os_durable::Host, &chip, &directory)?;
            println!(
                "build outputs of {chip} printed into {}",
                directory.display()
            );
        }
        Command::Generate {
            chip,
            check,
            print: None,
        } => {
            // rustfmt formats the whole PAC well within a minute of its
            // spawn.
            let rustfmt_limit = std::time::Duration::from_secs(60);
            oer_tools_registers_generate::generate(
                parent,
                &oer_tools_os_durable::Host,
                &ctx.root,
                &chip,
                check,
                rustfmt_limit,
            )?;
            println!(
                "register outputs of {chip} {}",
                if check { "verified" } else { "written" }
            );
        }
        Command::Device { path, print } => {
            let name = oer_tools_registers_generate::device(
                &oer_tools_os_durable::Host,
                &ctx.root.join(&path),
                print.as_deref(),
            )?;
            println!("device {name} at {} valid", path.display());
            if let Some(print) = print {
                println!("its render printed into {}", print.display());
            }
        }
        Command::Unit { path, print } => {
            let name = oer_tools_registers_generate::unit(
                &oer_tools_os_durable::Host,
                &ctx.root.join(&path),
                print.as_deref(),
            )?;
            println!("unit {name} at {} valid", path.display());
            if let Some(print) = print {
                println!("its render printed into {}", print.display());
            }
        }
        Command::Signatures {
            chip,
            idf,
            sdkconfig,
            libc_include,
            clang,
            check,
            output,
        } => {
            oer_tools_registers_generate::signatures::run(
                parent,
                &ctx,
                oer_tools_registers_generate::signatures::Options {
                    chip,
                    idf,
                    sdkconfig,
                    libc_include,
                    clang,
                    check,
                    output,
                },
            )?;
        }
        Command::SignatureFixtures { clang } => {
            oer_tools_registers_generate::signatures::record_fixtures(parent, &clang)?;
            println!("signature fixtures recorded");
        }
        Command::Check(Check::Inventory { chip, output }) => {
            oer_tools_registers_generate::checks::inventory::run(&ctx, &chip, output)?;
        }
    }
    Ok(())
}
fn main() -> oer_tools_os_process::stub::Role<std::process::ExitCode> {
    // The heap's limit, first: a program the stub starts runs without it.
    if let Err(error) =
        oer_tools_os_process::heap::limit(oer_tools_os_process::heap::TOOL_DATA_BYTES)
    {
        eprintln!("error: the heap's limit: {error}");
        return oer_tools_os_process::stub::Role::Tool(std::process::ExitCode::FAILURE);
    }
    oer_tools_os_process::route(registers)
}

fn registers(parent: oer_tools_os_process::Parent) -> std::process::ExitCode {
    if oer_tools_repository_command_tree::requested() {
        use clap::CommandFactory as _;
        let tree = oer_tools_repository_command_tree::command_tree(
            &Cli::command(),
            &[String::from("registers")],
        );
        return match oer_tools_repository_command_tree::json(&tree) {
            Ok(json) => {
                println!("{json}");
                std::process::ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("register publication failed: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    match run(parent) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("register publication failed: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
