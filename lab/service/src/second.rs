//! The second router as an access point, for as long as its client asks: the service changes what each radio does and has this
//! host's way to the stations, and a case says only what is served (`oer_lab_router::second`).

use std::time::{Duration, Instant};

use oer_host_os_process::Parent;
use oer_lab_capture::Machine as _;
use oer_lab_laptop::shell::Shell;
use oer_lab_model::Stand;
use oer_lab_records::laptop::{LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork};
use oer_lab_records::router::RouterCoexistence;
use oer_lab_records::second_router::{LONGEST_DELAY_MS, SecondServe, SecondServed};
use oer_lab_router::second::{self, BEAT};
use oer_lab_router::ssh::{Remote, Ssh};
use oer_lab_station::serve::Served;

use crate::router::fixture;
use crate::service::OperationIo;

type Result<T> = std::result::Result<T, String>;

const POLL: Duration = Duration::from_millis(100);

/// Serve `asked` until the client stops it, and take it down whatever came of it.
pub(crate) fn run(
    parent: Parent,
    asked: &SecondServe,
    stand: &Stand,
    io: &OperationIo,
) -> Result<serde_json::Value> {
    let mut router = fixture(parent, stand)?;
    let country = crate::laptop::country(stand)?;
    let served = network_of(asked, &router.channels, country)?;
    let (mut second, phy) = crate::observer::host(parent, stand)?;
    let mut host = Shell::new(parent)?;
    oer_lab_router::router::stop(&mut router.ssh, &router.radio, &router.interface)?;
    let of = (&served, country, asked.delay_ms);
    let serves = serves(&mut host, (&mut second, &phy), of, io);
    match (serves, ends(&mut host, &mut second)) {
        (Ok(served), Ok(())) => serde_json::to_value(served).map_err(|error| error.to_string()),
        (Err(why), Ok(())) | (Ok(_), Err(why)) => Err(why),
        (Err(why), Err(left)) => Err(format!("{why}; {left}")),
    }
}

/// What it says of the network that it serves.
pub(crate) fn state(parent: Parent, stand: &Stand) -> Result<serde_json::Value> {
    let (mut second, _) = crate::observer::host(parent, stand)?;
    let state = second::state(&mut second)?;
    serde_json::to_value(state).map_err(|error| error.to_string())
}

/// The network that is asked for, or why there is none such.
fn network_of(asked: &SecondServe, channels: &[u8], country: &str) -> Result<Served> {
    if !channels.contains(&asked.channel) {
        return Err(format!(
            "channel {} is not among the router's channels {channels:?} in the stand file",
            asked.channel
        ));
    }
    if asked.delay_ms > LONGEST_DELAY_MS {
        return Err(format!(
            "a way is longer by {LONGEST_DELAY_MS} ms at the most, not by {}",
            asked.delay_ms
        ));
    }
    let network = LaptopNetwork::Ht {
        width: asked.width,
        security: asked.security,
        coexistence: match asked.coexistence {
            RouterCoexistence::Ignored => LaptopCoexistence::Ignored,
            RouterCoexistence::Heeded { scan_seconds } => {
                LaptopCoexistence::Heeded { scan_seconds }
            }
        },
        beacons: LaptopBeacons::Open,
        name: LaptopName::Unsaid,
    };
    Served::new(
        &asked.ssid,
        &asked.passphrase,
        asked.channel,
        network,
        country,
    )
}

fn serves(
    host: &mut Shell,
    (second, phy): (&mut Ssh, &str),
    (served, country, delay_ms): (&Served, &str, u16),
    io: &OperationIo,
) -> Result<SecondServed> {
    let ends = second::ends(second)?;
    let began = second::serve(second, phy, (served, country), (ends.host, delay_ms))?;
    host.run(&second::way_script(ends.second))?;
    io.output.ready();
    let mut said = Instant::now();
    while !io.stop.load(std::sync::atomic::Ordering::SeqCst) {
        if said.elapsed() >= BEAT {
            second::goes_on(second, country)?;
            said = Instant::now();
        }
        std::thread::sleep(POLL);
    }
    let ended = second::goes_on(second, country)?;
    Ok(SecondServed { began, ended })
}

/// The box in its known state, and this host without a way to its stations. Each is asked, whatever the other says.
pub(crate) fn ends(host: &mut Shell, second: &mut Ssh) -> Result<()> {
    let quiet = Remote::run(second, &second::end_script())
        .map(drop)
        .map_err(|error| format!("the second router serves still: {error}"));
    let way = host
        .run(&second::no_way_script())
        .map(drop)
        .map_err(|error| format!("this host has a way to its stations still: {error}"));
    quiet.and(way)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_lab_records::router::{ManagementProtection, RouterChannelWidth, RouterSecurity};

    /// A channel that the stand file does not name, a way that is too long and a key that would be another line are refused
    /// before anything is asked of a router.
    #[test]
    fn what_the_stand_does_not_allow_is_refused_first() {
        let asked = SecondServe {
            ssid: "ours".to_owned(),
            passphrase: "a made-up key".to_owned(),
            channel: 13,
            width: RouterChannelWidth::Mhz40Below,
            security: RouterSecurity::Wpa2(ManagementProtection::Offered),
            coexistence: RouterCoexistence::Ignored,
            delay_ms: LONGEST_DELAY_MS,
        };
        let of = |asked: &SecondServe| network_of(asked, &[9, 13], "DE").map(drop);
        assert_eq!(of(&asked), Ok(()));
        for refused in [
            SecondServe {
                channel: 6,
                ..asked.clone()
            },
            SecondServe {
                delay_ms: LONGEST_DELAY_MS + 1,
                ..asked.clone()
            },
            SecondServe {
                passphrase: "two\nlines of it".to_owned(),
                ..asked
            },
        ] {
            assert!(of(&refused).is_err(), "{refused:?}");
        }
    }
}
