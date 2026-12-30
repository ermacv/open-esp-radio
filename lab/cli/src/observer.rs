//! `cargo stand observer`: the radio of the laboratory's that observes the air, through the LAB service.

use std::{path::PathBuf, process::ExitCode};

use oer_lab_client::protocol::Operation;
use oer_lab_records::{readiness::OBSERVER, router::CAPTURE_OCTETS};

use crate::Result;
use crate::laptop::{Ear, WidthArg};

#[derive(clap::Parser)]
#[command(name = "cargo stand observer", no_binary_name = true)]
pub(crate) struct ObserverCli {
    #[command(subcommand)]
    command: ObserverCommand,
}

#[derive(clap::Subcommand)]
enum ObserverCommand {
    /// Listen for so long and keep what was heard as a pcap file; print what the capture
    /// says of itself as JSON. It sends nothing, may stand beside a run on the channel, and hears no HE frame.
    Listen {
        #[arg(long)]
        channel: u8,
        #[arg(long, value_enum, default_value_t = WidthArg::Ht20)]
        width: WidthArg,
        #[arg(long, value_name = "SECONDS")]
        seconds: u16,
        /// The file, which must not exist.
        #[arg(long, value_name = "FILE")]
        output: PathBuf,
    },
}

pub(crate) fn observer(owner: String, cli: ObserverCli) -> Result<ExitCode> {
    let ObserverCommand::Listen {
        channel,
        width,
        seconds,
        output,
    } = cli.command;
    let ear = Ear {
        resource: OBSERVER,
        name: "the observer",
        command: "stand observer listen",
        asks: |channel, width| Operation::Observe {
            channel,
            width,
            octets: CAPTURE_OCTETS,
        },
    };
    ear.listens(owner, channel, width, seconds, &output)
}
