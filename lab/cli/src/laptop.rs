//! `cargo stand laptop`: the Wi-Fi radio of the lab's laptop through the LAB service, under a lease of its own or
//! the caller's.

use std::{io::Write as _, path::PathBuf, process::ExitCode, time::Duration};

use oer_lab_client::{client::Event, protocol::Operation};
use oer_lab_records::{
    claims::{
        Claim,
        spectrum::{Emits, Need, Spectrum},
    },
    laptop::LaptopOperation,
    readiness::LAPTOP,
    router::{CAPTURE_OCTETS, CaptureReport, CaptureWidth},
};
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use crate::Result;

#[derive(clap::Parser)]
#[command(name = "cargo stand laptop", no_binary_name = true)]
pub(crate) struct LaptopCli {
    #[command(subcommand)]
    command: LaptopCommand,
}

#[derive(clap::Subcommand)]
enum LaptopCommand {
    /// Listen for so long and keep what was heard as a pcap file; print what the capture
    /// says of itself as JSON. It sends nothing, and may stand beside a run on the channel.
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

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum WidthArg {
    Ht20,
    Ht40Above,
    Ht40Below,
}

impl WidthArg {
    const fn of(self) -> (CaptureWidth, ChannelWidth) {
        match self {
            Self::Ht20 => (CaptureWidth::Ht20, ChannelWidth::Mhz20),
            Self::Ht40Above => (CaptureWidth::Ht40Above, ChannelWidth::Mhz40Above),
            Self::Ht40Below => (CaptureWidth::Ht40Below, ChannelWidth::Mhz40Below),
        }
    }
}

pub(crate) fn laptop(owner: String, cli: LaptopCli) -> Result<ExitCode> {
    let LaptopCommand::Listen {
        channel,
        width,
        seconds,
        output,
    } = cli.command;
    let (recorded, width) = width.of();
    let on = Ghz2_4Channel::new(channel, width).map_err(|error| error.to_string())?;
    let mut file = std::fs::File::create_new(&output)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    let mut claims = vec![Claim::exclusive(LAPTOP)];
    claims.extend(Spectrum::wifi(on, Need::None, Emits::None).claims());
    let mut client = crate::service::lease(owner, String::from("stand laptop listen"), claims)?;
    let mut running = client.start(Operation::Laptop {
        request: LaptopOperation::Listen {
            channel,
            width: recorded,
            octets: CAPTURE_OCTETS,
        },
    })?;
    let stop = std::sync::Arc::new(running.input());
    let result = loop {
        match running.event() {
            Event::Ready => {
                eprintln!("stand: the laptop listens");
                let stop = std::sync::Arc::clone(&stop);
                std::thread::spawn(move || {
                    // A signal ends the wait early, and the capture with it.
                    drop(oer_os_process::sleep(Duration::from_secs(seconds.into())));
                    drop(stop.cancel());
                });
            }
            Event::Output(bytes) => file.write_all(&bytes)?,
            Event::Lost(bytes) => {
                drop(stop.cancel());
                eprintln!("stand: {bytes} octets of the capture were lost on their way here");
            }
            Event::Finished(result) => break result,
        }
    };
    let report: CaptureReport = serde_json::from_value(result?)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(crate::service::end_lease(&mut client, ExitCode::SUCCESS))
}
