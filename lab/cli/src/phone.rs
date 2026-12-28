//! `cargo stand phone`: the lab's phone through the LAB service, under a lease of
//! its own or the caller's.

use std::{io::Read as _, net::Ipv4Addr, process::ExitCode};

use oer_lab_client::{client::Client, protocol::Operation};
use oer_lab_records::{
    claims::{AIR, Claim},
    phone::{PhoneEchoes, PhoneJoined, PhoneOperation, PhoneWifi},
    readiness::{PHONE, ROUTER},
    router::{EchoCount, RouterChannelWidth, RouterOperation},
};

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
    /// The phone joins the router's WPA2 network, twenty echoes go each way
    /// and it forgets the network: a line for each. The phone lies on USB,
    /// unlocked, and nobody works it meanwhile.
    Check,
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
        PhoneCommand::Check => {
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
                vec![
                    Claim::exclusive(PHONE),
                    Claim::exclusive(ROUTER),
                    Claim::exclusive(AIR),
                ],
            )?;
            let whole = check(&mut client, channel)?;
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

/// Whether every echo was answered.
fn check(client: &mut Client, channel: u8) -> Result<bool> {
    let (ssid, passphrase) = (format!("oer-phone-{}", random(4)?), random(16)?);
    crate::service::run(
        client,
        Operation::Router {
            request: RouterOperation::ApplyStationProfile {
                ssid: ssid.clone(),
                passphrase: passphrase.clone(),
                channel,
                width: RouterChannelWidth::Ht20,
                forward_host: None,
            },
        },
    )?;
    let joined: PhoneJoined = asks(
        client,
        PhoneOperation::Join {
            ssid: ssid.clone(),
            passphrase: Some(passphrase),
        },
    )?;
    println!(
        "joined: {:?} at {} MHz, {} ms from the tap to the address",
        joined.link.security, joined.link.frequency_mhz, joined.took_ms
    );
    let address = joined
        .link
        .address
        .ok_or("the phone joined without an address")?;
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
        let echoes = crate::service::run(
            client,
            Operation::Router {
                request: RouterOperation::Ping {
                    address,
                    count: EchoCount::Ten,
                },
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
