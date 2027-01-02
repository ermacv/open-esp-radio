//! `cargo stand laptop`: the Wi-Fi radio of the lab's laptop through the LAB service, under a lease of its own or
//! the caller's.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use oer_host_os_process::Parent;
use oer_lab_client::{
    client::{Client, Event},
    protocol::Operation,
};
use oer_lab_records::{
    claims::{
        Claim,
        spectrum::{Emits, Need, Spectrum},
    },
    laptop::{LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork, LaptopOperation},
    readiness::LAPTOP,
    router::{
        CAPTURE_OCTETS, CaptureReport, CaptureWidth, ManagementProtection, RouterChannelWidth,
        RouterSecurity,
    },
};

use crate::membership::{Joins, LaptopArgs};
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
    /// Be an access point for so long: a network of WPA2, by a name and a passphrase that are
    /// made for it and that nobody is told, or an 802.11b one that carries nothing. Print how
    /// wide it came up and how wide it was at its end.
    Serve {
        #[arg(long)]
        channel: u8,
        #[arg(long, value_enum, default_value_t = NetworkArg::Ht20)]
        network: NetworkArg,
        /// Heed others on its channels, and ask the stations for a scan every so many seconds.
        #[arg(long, value_name = "SECONDS")]
        coexist: Option<u16>,
        /// Begin at 40 MHz whoever is there, and heed the stations' reports alone.
        #[arg(long, requires = "coexist")]
        unscanned: bool,
        #[arg(long, value_name = "SECONDS")]
        seconds: u16,
    },
    /// The laptop joins the router's network, twenty echoes go each way by the radio and it leaves.
    Check(LaptopArgs),
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum NetworkArg {
    /// 802.11b.
    Dsss,
    Ht20,
    Ht40Above,
    Ht40Below,
}

impl NetworkArg {
    pub(crate) const fn of(
        self,
        security: RouterSecurity,
        coexist: Option<u16>,
        unscanned: bool,
    ) -> LaptopNetwork {
        let width = match self {
            Self::Dsss => return LaptopNetwork::Dsss,
            Self::Ht20 => RouterChannelWidth::Mhz20,
            Self::Ht40Above => RouterChannelWidth::Mhz40Above,
            Self::Ht40Below => RouterChannelWidth::Mhz40Below,
        };
        LaptopNetwork::Ht {
            width,
            security,
            coexistence: match (coexist, unscanned) {
                (None, _) => LaptopCoexistence::Ignored,
                (Some(scan_seconds), false) => LaptopCoexistence::Heeded { scan_seconds },
                (Some(scan_seconds), true) => LaptopCoexistence::HeededUnscanned { scan_seconds },
            },
            beacons: LaptopBeacons::Open,
            name: LaptopName::Unsaid,
        }
    }

    pub(crate) const fn width(self) -> ChannelWidth {
        match self {
            Self::Dsss | Self::Ht20 => ChannelWidth::Mhz20,
            Self::Ht40Above => ChannelWidth::Mhz40Above,
            Self::Ht40Below => ChannelWidth::Mhz40Below,
        }
    }
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum WidthArg {
    Ht20,
    Ht40Above,
    Ht40Below,
}

impl WidthArg {
    /// A network of this width on `channel`, by its channel and by its record.
    pub(crate) fn serves(self, channel: u8) -> Result<(Ghz2_4Channel, RouterChannelWidth)> {
        let (width, record) = match self {
            Self::Ht20 => (ChannelWidth::Mhz20, RouterChannelWidth::Mhz20),
            Self::Ht40Above => (ChannelWidth::Mhz40Above, RouterChannelWidth::Mhz40Above),
            Self::Ht40Below => (ChannelWidth::Mhz40Below, RouterChannelWidth::Mhz40Below),
        };
        let on = Ghz2_4Channel::new(channel, width).map_err(|error| error.to_string())?;
        Ok((on, record))
    }

    const fn of(self) -> (CaptureWidth, ChannelWidth) {
        match self {
            Self::Ht20 => (CaptureWidth::Ht20, ChannelWidth::Mhz20),
            Self::Ht40Above => (CaptureWidth::Ht40Above, ChannelWidth::Mhz40Above),
            Self::Ht40Below => (CaptureWidth::Ht40Below, ChannelWidth::Mhz40Below),
        }
    }
}

pub(crate) fn laptop(
    parent: Parent,
    root: &Path,
    owner: String,
    cli: LaptopCli,
) -> Result<ExitCode> {
    match cli.command {
        LaptopCommand::Check(args) => crate::membership::check(
            parent,
            root,
            owner,
            &Joins::TheLaptop(args.password),
            &args.membership,
        ),
        LaptopCommand::Listen {
            channel,
            width,
            seconds,
            output,
        } => {
            let ear = Ear {
                resource: LAPTOP,
                name: "the laptop",
                command: "stand laptop listen",
                asks: |channel, width| Operation::Laptop {
                    request: LaptopOperation::Listen {
                        channel,
                        width,
                        octets: CAPTURE_OCTETS,
                    },
                },
            };
            ear.listens(owner, channel, width, seconds, &output)
        }
        LaptopCommand::Serve {
            channel,
            network,
            coexist,
            unscanned,
            seconds,
        } => {
            // Before the lease: a build holds nobody up.
            oer_lab_fixture::hostapd::build(parent, root)?;
            let on =
                Ghz2_4Channel::new(channel, network.width()).map_err(|error| error.to_string())?;
            let mut claims = vec![Claim::exclusive(LAPTOP)];
            claims.extend(Spectrum::wifi(on, Need::None, Emits::Normal).claims());
            let mut client =
                crate::service::lease(owner, String::from("stand laptop serve"), claims)?;
            let request = LaptopOperation::Serve {
                ssid: format!("oer-laptop-{}", crate::phone::random(4)?),
                passphrase: crate::phone::random(16)?,
                channel,
                network: network.of(
                    RouterSecurity::Wpa2(ManagementProtection::Off),
                    coexist,
                    unscanned,
                ),
            };
            let mut nothing = |_: &[u8]| Ok(());
            let request = Operation::Laptop { request };
            let served = during(
                &mut client,
                request,
                seconds,
                "the laptop serves",
                &mut nothing,
            )?;
            println!("{}", serde_json::to_string_pretty(&served)?);
            Ok(crate::service::end_lease(&mut client, ExitCode::SUCCESS))
        }
    }
}

/// A radio of the laboratory's that listens.
pub(crate) struct Ear {
    pub(crate) resource: &'static str,
    pub(crate) name: &'static str,
    /// What its lease is for.
    pub(crate) command: &'static str,
    pub(crate) asks: fn(u8, CaptureWidth) -> Operation,
}

impl Ear {
    /// It listens for `seconds` on `channel` into the new file `output`, under a lease of its own or the caller's.
    pub(crate) fn listens(
        &self,
        owner: String,
        channel: u8,
        width: WidthArg,
        seconds: u16,
        output: &Path,
    ) -> Result<ExitCode> {
        let (recorded, width) = width.of();
        let on = Ghz2_4Channel::new(channel, width).map_err(|error| error.to_string())?;
        let mut file = std::fs::File::create_new(output)
            .map_err(|error| format!("{}: {error}", output.display()))?;
        let mut claims = vec![Claim::exclusive(self.resource)];
        claims.extend(Spectrum::wifi(on, Need::None, Emits::None).claims());
        let mut client = crate::service::lease(owner, self.command.to_owned(), claims)?;
        let request = (self.asks)(channel, recorded);
        let does = format!("{} listens", self.name);
        let report = during(&mut client, request, seconds, &does, &mut |octets| {
            Ok(file.write_all(octets)?)
        })?;
        let report: CaptureReport = serde_json::from_value(report)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        Ok(crate::service::end_lease(&mut client, ExitCode::SUCCESS))
    }
}

/// Run `request` for `seconds` from the moment that it is done, as `does` says it, its octets to `takes`: its result.
pub(crate) fn during(
    client: &mut Client,
    request: Operation,
    seconds: u16,
    does: &str,
    takes: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<serde_json::Value> {
    let mut running = client.start(request)?;
    let stop = std::sync::Arc::new(running.input());
    loop {
        match running.event() {
            Event::Ready => {
                eprintln!("stand: {does}");
                let stop = std::sync::Arc::clone(&stop);
                std::thread::spawn(move || {
                    // A signal ends the wait early, and the operation with it.
                    drop(oer_host_os_process::sleep(Duration::from_secs(
                        seconds.into(),
                    )));
                    drop(stop.cancel());
                });
            }
            Event::Output(octets) => takes(&octets)?,
            Event::Lost(octets) => {
                drop(stop.cancel());
                eprintln!("stand: {octets} octets were lost on their way here");
            }
            Event::Finished(result) => return Ok(result?),
        }
    }
}
