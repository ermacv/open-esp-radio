//! `cargo stand phone`: the lab's phone through the LAB service, under a lease of
//! its own or the caller's.

use std::{io::Read as _, net::Ipv4Addr, process::ExitCode};

use oer_lab_client::{client::Client, protocol::Operation};
use oer_lab_records::{
    claims::{
        Claim,
        spectrum::{Emits, Need, Spectrum},
    },
    phone::{PhoneEchoes, PhoneJoined, PhoneOperation, PhoneWifi},
    readiness::{PHONE, ROUTER},
    router::{
        EchoCount, ManagementProtection, RouterChannelWidth, RouterCoexistence, RouterFormat,
        RouterOperation, RouterSecurity, RsnOverriding,
    },
};

use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

use crate::Result;

#[derive(clap::Parser)]
#[command(name = "cargo stand phone", no_binary_name = true)]
pub(crate) struct PhoneCli {
    #[command(subcommand)]
    command: PhoneCommand,
}

#[derive(clap::Subcommand)]
enum PhoneCommand {
    /// Print where the phone's Wi-Fi is as JSON; a network that is not ours
    /// has no name there. The phone lies on USB, unlocked.
    State,
    /// The phone joins the router's network, twenty echoes go each way
    /// and it forgets the network: a line for each. The phone lies on USB,
    /// unlocked, and nobody works it meanwhile.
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
    /// The network stops and starts once: the phone leaves it, and joins it again by a tap.
    #[arg(long)]
    restart: bool,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum SecurityArg {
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
}

impl SecurityArg {
    const fn is(self) -> RouterSecurity {
        match self {
            Self::Wpa2 => RouterSecurity::Wpa2(ManagementProtection::Off),
            Self::Wpa2Offered => RouterSecurity::Wpa2(ManagementProtection::Offered),
            Self::Wpa2Required => RouterSecurity::Wpa2(ManagementProtection::Required),
            Self::Wpa3 => RouterSecurity::Wpa3,
            Self::Mixed => RouterSecurity::Wpa2AndWpa3(RsnOverriding::Without),
            Self::MixedOverriding => RouterSecurity::Wpa2AndWpa3(RsnOverriding::With),
        }
    }
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum FormatArg {
    NonHt,
    Ht20,
    Ht40,
    He20,
    He40,
}

impl FormatArg {
    /// The part of the air that it takes on `channel`.
    fn over(self, channel: u8) -> Result<Ghz2_4Channel> {
        let width = match self {
            Self::NonHt | Self::Ht20 | Self::He20 => ChannelWidth::Mhz20,
            Self::Ht40 | Self::He40 if channel < 7 => ChannelWidth::Mhz40Above,
            Self::Ht40 | Self::He40 => ChannelWidth::Mhz40Below,
        };
        Ok(Ghz2_4Channel::new(channel, width).map_err(|error| error.to_string())?)
    }

    /// On `channel`, the secondary where the router has an HE network's too.
    const fn on(self, channel: u8) -> RouterFormat {
        let wide = if channel < 7 {
            RouterChannelWidth::Mhz40Above
        } else {
            RouterChannelWidth::Mhz40Below
        };
        match self {
            Self::NonHt => RouterFormat::NonHt,
            Self::Ht20 => RouterFormat::Ht(RouterChannelWidth::Mhz20),
            Self::Ht40 => RouterFormat::Ht(wide),
            Self::He20 => RouterFormat::He(RouterChannelWidth::Mhz20),
            Self::He40 => RouterFormat::He(wide),
        }
    }
}

/// Echoes each way: so many series of ten.
const SERIES: usize = 2;
const SENT: usize = SERIES * 10;

pub(crate) fn phone(owner: String, cli: PhoneCli) -> Result<ExitCode> {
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
        PhoneCommand::Check(args) => {
            let stand = oer_lab_model::Stand::load(
                &oer_os_files::Host,
                &oer_lab_model::paths::stand_file()?,
            )?;
            let channel = stand
                .router
                .as_ref()
                .and_then(|router| router.channels.first())
                .copied()
                .ok_or("the stand file names no [router] with a channel for the phone to join")?;
            let mut client = crate::service::lease(
                owner,
                String::from("stand phone check"),
                [Claim::exclusive(PHONE), Claim::exclusive(ROUTER)]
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
    oer_os_process::check_cancelled()?;
    let answer = crate::service::run(client, Operation::Phone { request })?;
    Ok(serde_json::from_value(answer)?)
}

fn router(client: &mut Client, request: RouterOperation) -> Result<serde_json::Value> {
    oer_os_process::check_cancelled()?;
    crate::service::run(client, Operation::Router { request })
}

/// Ask the phone where its Wi-Fi is until `holds`, `longest` at the most: how long it took.
fn until(
    client: &mut Client,
    longest: std::time::Duration,
    holds: impl Fn(&PhoneWifi) -> bool,
) -> Result<std::time::Duration> {
    let began = std::time::Instant::now();
    while !holds(&asks(client, PhoneOperation::State)?) {
        if began.elapsed() > longest {
            return Err(format!("the phone did not say so in {} s", longest.as_secs()).into());
        }
        oer_os_process::sleep(std::time::Duration::from_secs(1))?;
    }
    Ok(began.elapsed())
}

/// How long a phone may take to see that its network is gone.
const NOTICES: std::time::Duration = std::time::Duration::from_secs(60);
/// Whether every echo was answered.
fn check(client: &mut Client, channel: u8, args: &CheckArgs) -> Result<bool> {
    let (ssid, passphrase) = (format!("oer-phone-{}", random(4)?), random(16)?);
    let profile = router(
        client,
        RouterOperation::ApplyStationProfile {
            ssid: ssid.clone(),
            passphrase: passphrase.clone(),
            channel,
            format: args.format.on(channel),
            security: args.security.is(),
            coexistence: args
                .coexist
                .map_or(RouterCoexistence::Ignored, |scan_seconds| {
                    RouterCoexistence::Heeded { scan_seconds }
                }),
            forward_host: None,
        },
    )?;
    println!("network: {:?}, {profile}", args.security);
    let join = || PhoneOperation::Join {
        ssid: ssid.clone(),
        passphrase: Some(passphrase.clone()),
    };
    let joined: PhoneJoined = asks(client, join())?;
    println!(
        "joined: {:?} at {} MHz, {} ms from the tap to the address",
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
        // It may be on its owner's network by now, which it prefers: ours is tapped again, and asks for nothing.
        let again: PhoneJoined = asks(client, join())?;
        println!(
            "stopped and started: the phone left {} s behind the stop, and was back {} ms behind a tap",
            left.as_secs(),
            again.took_ms
        );
        address = again
            .link
            .address
            .ok_or("the phone joined again without an address")?;
    }
    let mut from_the_phone = Vec::new();
    for _ in 0..SERIES {
        let echoes: PhoneEchoes = asks(
            client,
            PhoneOperation::Ping {
                address: STATION_NETWORK,
                count: EchoCount::Ten,
            },
        )?;
        from_the_phone.extend(echoes.answered_us);
    }
    println!("phone to router: {}", said(&from_the_phone));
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
    let () = asks(client, PhoneOperation::Forget { ssid })?;
    println!("forgotten");
    Ok([from_the_phone, from_the_router]
        .iter()
        .all(|answered_us| answered_us.len() == SENT))
}

/// The time of each echo in the router's report of a series, each once.
fn answered(echoes: &serde_json::Value) -> Result<Vec<u32>> {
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
const STATION_NETWORK: Ipv4Addr = Ipv4Addr::new(10, 231, 0, 1);

fn said(answered_us: &[u32]) -> String {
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
fn random(octets: usize) -> Result<String> {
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
