//! `cargo stand observer`: the radio of the laboratory's that observes the air, through the LAB service.

use std::{path::PathBuf, process::ExitCode};

use oer_lab_client::protocol::Operation;
use oer_lab_records::{
    claims::{
        Claim,
        spectrum::{Emits, Need, Spectrum},
    },
    readiness::{OBSERVER, ROUTER},
    router::{CAPTURE_OCTETS, ManagementProtection, RouterCoexistence, RouterSecurity},
    second_router::SecondServe,
};

use crate::Result;
use crate::laptop::{Ear, WidthArg, during};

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
    /// Be the second router for so long: an access point of WPA2, by a name and a passphrase that are made for it and that
    /// nobody is told, whose stations reach this host. Print how wide it came up and how wide it was at its end.
    Serve {
        #[arg(long)]
        channel: u8,
        #[arg(long, value_enum, default_value_t = WidthArg::Ht20)]
        width: WidthArg,
        /// Heed others on its channels, and ask the stations for a scan every so many seconds.
        #[arg(long, value_name = "SECONDS")]
        coexist: Option<u16>,
        /// How much longer the way to its stations is.
        #[arg(long, value_name = "MILLISECONDS", default_value_t = 0)]
        delay: u16,
        #[arg(long, value_name = "SECONDS")]
        seconds: u16,
    },
}

pub(crate) fn observer(owner: String, cli: ObserverCli) -> Result<ExitCode> {
    let (channel, width, seconds, output) = match cli.command {
        ObserverCommand::Listen {
            channel,
            width,
            seconds,
            output,
        } => (channel, width, seconds, output),
        ObserverCommand::Serve {
            channel,
            width,
            coexist,
            delay,
            seconds,
        } => {
            let (on, width) = width.serves(channel)?;
            let mut claims = vec![Claim::exclusive(OBSERVER), Claim::exclusive(ROUTER)];
            claims.extend(Spectrum::wifi(on, Need::None, Emits::Normal).claims());
            let request = Operation::SecondRouter {
                request: SecondServe {
                    ssid: format!("oer-second-{}", crate::phone::random(4)?),
                    passphrase: crate::phone::random(16)?,
                    channel,
                    width,
                    security: RouterSecurity::Wpa2(ManagementProtection::Offered),
                    coexistence: match coexist {
                        None => RouterCoexistence::Ignored,
                        Some(scan_seconds) => RouterCoexistence::Heeded { scan_seconds },
                    },
                    delay_ms: delay,
                },
            };
            let mut client =
                crate::service::lease(owner, String::from("stand observer serve"), claims)?;
            let mut nothing = |_: &[u8]| Ok(());
            let does = "the second router serves";
            let served = during(&mut client, request, seconds, does, &mut nothing)?;
            println!("{}", serde_json::to_string_pretty(&served)?);
            return Ok(crate::service::end_lease(&mut client, ExitCode::SUCCESS));
        }
    };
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
