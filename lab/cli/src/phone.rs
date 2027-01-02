//! `cargo stand phone`: the lab's phone through the LAB service, under a lease of
//! its own or the caller's.

use std::{io::Read as _, net::Ipv4Addr, path::Path, process::ExitCode};

use oer_lab_client::{
    client::{Client, Running},
    protocol::Operation,
};
use oer_lab_records::{
    claims::{
        Claim,
        spectrum::{Emits, Need, Spectrum},
    },
    laptop::{LaptopNetwork, LaptopOperation, SERVED_ADDRESS},
    phone::{
        PhoneCountry, PhoneEchoes, PhoneHears, PhoneJoined, PhoneKey, PhoneOperation, PhoneWifi,
    },
    readiness::{LAPTOP, PHONE, ROUTER},
    router::{
        EchoCount, HeBasicSet, ManagementProtection, PersonalTransition, RouterChannelWidth,
        RouterCoexistence, RouterFormat, RouterOperation, RouterSecurity, RsnOverriding,
    },
};

use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use oer_host_os_process::Parent;

use crate::{Result, laptop::NetworkArg};

#[derive(clap::Parser)]
#[command(name = "cargo stand phone", no_binary_name = true)]
pub(crate) struct PhoneCli {
    #[command(subcommand)]
    command: PhoneCommand,
}

#[derive(clap::Subcommand)]
enum PhoneCommand {
    /// Print where the phone's Wi-Fi is as JSON; a network that is not ours
    /// has no name there. The phone lies on USB.
    State,
    /// Print the country whose rules the phone's Wi-Fi goes by, as JSON: with one that has no channel 13 its list shows no
    /// network there.
    Country,
    /// The laptop serves a network, and the phone's radio scans for it: what it heard, whatever its settings show.
    Hears {
        /// One of 1 to 13; the stand file's else.
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=13))]
        channel: Option<u8>,
        /// The phone's Wi-Fi goes off and on again before.
        #[arg(long)]
        restart_wifi: bool,
    },
    /// The phone joins the router's network, twenty echoes go each way
    /// and it forgets the network: a line for each. The phone lies on USB,
    /// and nobody works it meanwhile.
    Check(CheckArgs),
}

#[derive(clap::Args)]
struct CheckArgs {
    /// How the network is joined.
    #[arg(long, value_enum, default_value_t = SecurityArg::Wpa2)]
    security: SecurityArg,
    /// The best of its frames.
    #[arg(long, value_enum, default_value_t = FormatArg::Ht20)]
    format: FormatArg,
    /// The network heeds others on its channels and asks for a scan every so many seconds.
    #[arg(long, value_name = "SECONDS")]
    coexist: Option<u16>,
    /// The laptop is the access point and not the router.
    #[arg(long, conflicts_with = "restart")]
    laptop: bool,
    /// The network stops and starts once: the phone leaves it, and comes back by itself.
    #[arg(long)]
    restart: bool,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum SecurityArg {
    Wpa2,
    /// WPA2 whose management frames may be protected.
    Wpa2Offered,
    /// WPA2 whose management frames have to be.
    Wpa2Required,
    Wpa3,
    /// WPA2 and WPA3 at once.
    Mixed,
    /// The same, with the elements of RSN overriding.
    MixedOverriding,
    /// WPA2 and WPA3 at once, where the elements of RSN overriding alone have WPA3.
    MixedOverridingAlone,
    /// WPA2 and WPA3 at once, which says to each station of WPA3 that the transition is over.
    MixedTransitionOver,
}

impl SecurityArg {
    pub(crate) const fn is(self) -> RouterSecurity {
        match self {
            Self::Wpa2 => RouterSecurity::Wpa2(ManagementProtection::Off),
            Self::Wpa2Offered => RouterSecurity::Wpa2(ManagementProtection::Offered),
            Self::Wpa2Required => RouterSecurity::Wpa2(ManagementProtection::Required),
            Self::Wpa3 => RouterSecurity::Wpa3,
            Self::Mixed => mixed(RsnOverriding::Without, PersonalTransition::Open),
            Self::MixedOverriding => mixed(RsnOverriding::With, PersonalTransition::Open),
            Self::MixedOverridingAlone => mixed(RsnOverriding::Alone, PersonalTransition::Open),
            Self::MixedTransitionOver => mixed(RsnOverriding::Without, PersonalTransition::Over),
        }
    }
}

impl SecurityArg {
    /// By what the phone joins a network of it. It knows nothing of elements that override, and takes SAE where the RSN element
    /// has it.
    fn of_the_phone(self, passphrase: String) -> PhoneKey {
        match self {
            Self::Wpa2 | Self::Wpa2Offered | Self::Wpa2Required | Self::MixedOverridingAlone => {
                PhoneKey::Wpa2(passphrase)
            }
            Self::Wpa3 | Self::Mixed | Self::MixedOverriding | Self::MixedTransitionOver => {
                PhoneKey::Wpa3(passphrase)
            }
        }
    }
}

const fn mixed(overriding: RsnOverriding, transition: PersonalTransition) -> RouterSecurity {
    RouterSecurity::Wpa2AndWpa3 {
        overriding,
        transition,
    }
}

/// An HE network that demands what every HE station has.
const fn of_he(width: RouterChannelWidth) -> RouterFormat {
    RouterFormat::He {
        width,
        basic: HeBasicSet::To7,
    }
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum FormatArg {
    NonHt,
    Ht20,
    Ht40,
    He20,
    He40,
}

impl FormatArg {
    /// The part of the air that it takes on `channel`.
    pub(crate) fn over(self, channel: u8) -> Result<Ghz2_4Channel> {
        let width = match self {
            Self::NonHt | Self::Ht20 | Self::He20 => ChannelWidth::Mhz20,
            Self::Ht40 | Self::He40 if channel < 7 => ChannelWidth::Mhz40Above,
            Self::Ht40 | Self::He40 => ChannelWidth::Mhz40Below,
        };
        Ok(Ghz2_4Channel::new(channel, width).map_err(|error| error.to_string())?)
    }

    /// On `channel`, the secondary where the router has an HE network's too.
    pub(crate) const fn on(self, channel: u8) -> RouterFormat {
        let wide = if channel < 7 {
            RouterChannelWidth::Mhz40Above
        } else {
            RouterChannelWidth::Mhz40Below
        };
        match self {
            Self::NonHt => RouterFormat::NonHt,
            Self::Ht20 => RouterFormat::Ht(RouterChannelWidth::Mhz20),
            Self::Ht40 => RouterFormat::Ht(wide),
            Self::He20 => of_he(RouterChannelWidth::Mhz20),
            Self::He40 => of_he(wide),
        }
    }

    /// The laptop's network of it on `channel`.
    pub(crate) fn of_the_laptop(
        self,
        channel: u8,
        security: RouterSecurity,
        coexist: Option<u16>,
    ) -> Result<LaptopNetwork> {
        let network = match self {
            Self::Ht20 => NetworkArg::Ht20,
            Self::Ht40 if channel < 7 => NetworkArg::Ht40Above,
            Self::Ht40 => NetworkArg::Ht40Below,
            Self::NonHt | Self::He20 | Self::He40 => {
                return Err("the laptop serves ht20 and ht40".into());
            }
        };
        Ok(network.of(security, coexist, false))
    }
}

/// Echoes each way: so many series of ten.
pub(crate) const SERIES: usize = 2;
pub(crate) const SENT: usize = SERIES * 10;

/// The first of the channels that the stand file allows the router.
pub(crate) fn channel() -> Result<u8> {
    let stand = oer_lab_model::Stand::load(
        &oer_host_os_files::Host,
        &oer_lab_model::paths::stand_file()?,
    )?;
    stand
        .router
        .as_ref()
        .and_then(|router| router.channels.first())
        .copied()
        .ok_or_else(|| "the stand file names no [router] with a channel".into())
}

pub(crate) fn phone(parent: Parent, root: &Path, owner: String, cli: PhoneCli) -> Result<ExitCode> {
    match cli.command {
        PhoneCommand::State => {
            let mut client = crate::service::lease(
                owner,
                String::from("stand phone state"),
                vec![Claim::exclusive(PHONE)],
            )?;
            let wifi: PhoneWifi = asks(&mut client, PhoneOperation::State)?;
            println!("{}", serde_json::to_string_pretty(&wifi)?);
            Ok(crate::service::end_lease(&mut client, ExitCode::SUCCESS))
        }
        PhoneCommand::Country => {
            let mut client = crate::service::lease(
                owner,
                String::from("stand phone country"),
                vec![Claim::exclusive(PHONE)],
            )?;
            let country: PhoneCountry = asks(&mut client, PhoneOperation::Country)?;
            println!("{}", serde_json::to_string_pretty(&country)?);
            Ok(crate::service::end_lease(&mut client, ExitCode::SUCCESS))
        }
        PhoneCommand::Hears {
            channel: on,
            restart_wifi,
        } => {
            let channel = match on {
                Some(channel) => channel,
                None => channel()?,
            };
            oer_lab_fixture::hostapd::build(parent, root)?;
            let air = Spectrum::wifi(FormatArg::Ht20.over(channel)?, Need::Strict, Emits::Normal);
            let mut client = crate::service::lease(
                owner,
                String::from("stand phone hears"),
                [Claim::exclusive(PHONE), Claim::exclusive(LAPTOP)]
                    .into_iter()
                    .chain(air.claims())
                    .collect(),
            )?;
            if restart_wifi {
                let () = asks(&mut client, PhoneOperation::RestartWifi)?;
                println!("the phone's Wi-Fi went off and is on again");
            }
            let (ssid, passphrase) = (format!("oer-phone-{}", random(4)?), random(16)?);
            let network = FormatArg::Ht20.of_the_laptop(channel, SecurityArg::Wpa2.is(), None)?;
            let running = serves(&mut client, channel, network, &ssid, &passphrase)?;
            for _ in 0..3 {
                let heard: PhoneHears =
                    asks(&mut client, PhoneOperation::Hears { ssid: ssid.clone() })?;
                println!("{}", serde_json::to_string(&heard)?);
            }
            running.cancel()?;
            running.finish(&mut std::io::sink())?;
            Ok(crate::service::end_lease(&mut client, ExitCode::SUCCESS))
        }
        PhoneCommand::Check(args) => {
            let channel = channel()?;
            if args.laptop {
                oer_lab_fixture::hostapd::build(parent, root)?;
            }
            let mut client = crate::service::lease(
                owner,
                String::from("stand phone check"),
                [
                    Claim::exclusive(PHONE),
                    Claim::exclusive(if args.laptop { LAPTOP } else { ROUTER }),
                ]
                .into_iter()
                // Its channel alone, so that an ear may stand beside it there.
                .chain(
                    Spectrum::wifi(args.format.over(channel)?, Need::Strict, Emits::Normal)
                        .claims(),
                )
                .collect(),
            )?;
            let whole = check(&mut client, channel, &args)?;
            let code = if whole {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
            Ok(crate::service::end_lease(&mut client, code))
        }
    }
}

fn asks<T: serde::de::DeserializeOwned>(client: &mut Client, request: PhoneOperation) -> Result<T> {
    // A person who ends the check ends it before its next step; the lease's end takes the rest back.
    oer_host_os_process::check_cancelled()?;
    let answer = crate::service::run(client, Operation::Phone { request })?;
    Ok(serde_json::from_value(answer)?)
}

fn router(client: &mut Client, request: RouterOperation) -> Result<serde_json::Value> {
    oer_host_os_process::check_cancelled()?;
    crate::service::run(client, Operation::Router { request })
}

/// Ask the phone where its Wi-Fi is until `holds`, `longest` at the most: how long it took.
fn until(
    client: &mut Client,
    longest: std::time::Duration,
    mut holds: impl FnMut(&PhoneWifi) -> bool,
) -> Result<std::time::Duration> {
    let began = std::time::Instant::now();
    while !holds(&asks(client, PhoneOperation::State)?) {
        if began.elapsed() > longest {
            return Err(format!("the phone did not say so in {} s", longest.as_secs()).into());
        }
        oer_host_os_process::sleep(std::time::Duration::from_secs(1))?;
    }
    Ok(began.elapsed())
}

/// How long a phone may take to see that its network is gone.
const NOTICES: std::time::Duration = std::time::Duration::from_secs(60);
/// Whether every echo was answered.
fn check(client: &mut Client, channel: u8, args: &CheckArgs) -> Result<bool> {
    let (ssid, passphrase) = (format!("oer-phone-{}", random(4)?), random(16)?);
    // The laptop serves as long as its operation runs, and its end tells of the network.
    let served = if args.laptop {
        let network = args
            .format
            .of_the_laptop(channel, args.security.is(), args.coexist)?;
        Some(serves(client, channel, network, &ssid, &passphrase)?)
    } else {
        let profile = router(
            client,
            RouterOperation::ApplyStationProfile {
                ssid: ssid.clone(),
                passphrase: passphrase.clone(),
                password_identifier: None,
                channel,
                format: args.format.on(channel),
                security: args.security.is(),
                coexistence: args
                    .coexist
                    .map_or(RouterCoexistence::Ignored, |scan_seconds| {
                        RouterCoexistence::Heeded { scan_seconds }
                    }),
                forward_host: None,
                told: None,
            },
        )?;
        println!("network: {:?}, {profile}", args.security);
        None
    };
    let joined: PhoneJoined = asks(
        client,
        PhoneOperation::Join {
            ssid: ssid.clone(),
            by: args.security.of_the_phone(passphrase.clone()),
        },
    )?;
    println!(
        "joined: {:?} at {} MHz, {} ms from the offer to the address",
        joined.link.security, joined.link.frequency_mhz, joined.took_ms
    );
    let mut address = joined
        .link
        .address
        .ok_or("the phone joined without an address")?;
    if args.restart {
        router(client, RouterOperation::StopAccessPoint)?;
        // The phone notices some time later. What comes back has first to be gone.
        let left = until(client, NOTICES, |wifi| !matches!(wifi, PhoneWifi::Ours(_)))?;
        router(client, RouterOperation::StartAccessPoint)?;
        // The offer stands, and nobody asks it to come back.
        let mut again = None;
        let took = until(client, NOTICES, |wifi| match wifi {
            PhoneWifi::Ours(link) => {
                again = link.address;
                again.is_some()
            }
            PhoneWifi::Off | PhoneWifi::Nowhere | PhoneWifi::Another => false,
        })?;
        println!(
            "stopped and started: the phone left {} s behind the stop, and came back by itself {} s behind the start",
            left.as_secs(),
            took.as_secs()
        );
        address = again.ok_or("the phone joined again without an address")?;
    }
    let mut from_the_phone = Vec::new();
    for _ in 0..SERIES {
        let echoes: PhoneEchoes = asks(
            client,
            PhoneOperation::Ping {
                address: if args.laptop {
                    SERVED_ADDRESS
                } else {
                    STATION_NETWORK
                },
                count: EchoCount::Ten,
            },
        )?;
        from_the_phone.extend(echoes.answered_us);
    }
    println!("phone to the access point: {}", said(&from_the_phone));
    let mut whole = from_the_phone.len() == SENT;
    // The laptop's echoes are the phone's.
    if !args.laptop {
        let mut from_the_router = Vec::new();
        for _ in 0..SERIES {
            let echoes = router(
                client,
                RouterOperation::Ping {
                    address,
                    count: EchoCount::Ten,
                },
            )?;
            from_the_router.extend(answered(&echoes)?);
        }
        println!("router to phone: {}", said(&from_the_router));
        whole &= from_the_router.len() == SENT;
    }
    let () = asks(client, PhoneOperation::Forget { ssid })?;
    println!("forgotten");
    if let Some(running) = served {
        running.cancel()?;
        println!("the laptop: {}", running.finish(&mut std::io::sink())?);
    }
    Ok(whole)
}

/// The laptop's `network` on `channel`, once it is on the air.
pub(crate) fn serves(
    client: &mut Client,
    channel: u8,
    network: LaptopNetwork,
    ssid: &str,
    passphrase: &str,
) -> Result<Running> {
    let (running, _) = crate::membership::begin(
        client,
        Operation::Laptop {
            request: LaptopOperation::Serve {
                ssid: ssid.to_owned(),
                passphrase: passphrase.to_owned(),
                channel,
                network,
            },
        },
    )?;
    println!("network: {network:?}, the laptop's, on channel {channel}");
    Ok(running)
}

/// The time of each echo in the router's report of a series, each once.
pub(crate) fn answered(echoes: &serde_json::Value) -> Result<Vec<u32>> {
    let replies = echoes["replies"]
        .as_array()
        .ok_or("the router's report of its echoes names no replies")?;
    replies
        .iter()
        .filter(|reply| reply["duplicate"] != true)
        .map(|reply| {
            reply["rtt_us"]
                .as_u64()
                .and_then(|us| u32::try_from(us).ok())
                .ok_or_else(|| "a reply in the router's report has no time".into())
        })
        .collect()
}

/// The router's address on the stand's station network (`lab/router/README.md`).
pub(crate) const STATION_NETWORK: Ipv4Addr = Ipv4Addr::new(10, 231, 0, 1);

pub(crate) fn said(answered_us: &[u32]) -> String {
    let range = answered_us.iter().min().zip(answered_us.iter().max());
    match range {
        Some((least, most)) => format!(
            "{} of {SENT}, {} to {} ms",
            answered_us.len(),
            least / 1_000,
            most / 1_000
        ),
        None => format!("0 of {SENT}"),
    }
}

/// So many octets of the host's random source, as hexadecimal digits.
pub(crate) fn random(octets: usize) -> Result<String> {
    let mut drawn = vec![0; octets];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut drawn))
        .map_err(|error| format!("read the host's random source: {error}"))?;
    Ok(drawn.iter().map(|octet| format!("{octet:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echoes_are_told_by_their_number_and_their_range() {
        let report = serde_json::json!({"replies": [
            {"duplicate": false, "rtt_us": 4_216, "sequence": 0},
            {"duplicate": true, "rtt_us": 5_000, "sequence": 0},
        ]});
        assert_eq!(answered(&report).unwrap(), [4_216]);
        assert!(answered(&serde_json::Value::Null).is_err());
        assert_eq!(said(&[]), "0 of 20");
        assert_eq!(said(&[3_250, 117_000, 40_000]), "3 of 20, 3 to 117 ms");
    }
}
