//! The lab router's operations, run by the service over the router's SSH
//! with the logic of `oer-lab-router`: the AP profile a run applies, the
//! station, station link, DHCP and ping views, the WPA2 checks, a deauthentication, the
//! routed network's check, the echo and departure observers, the AP
//! radio's airtime queue limits and a monitor capture. Every one needs a lease that holds the
//! router. The stand file names the router and
//! its AP; its secrets never leave the service.

use std::{sync::atomic::Ordering, time::Duration};

use oer_lab_arbiter::journal::Journal;
use oer_lab_capture::{
    channel::{Ghz2_4Channel, describe},
    monitor, quote,
};
use oer_lab_model::Stand;
use oer_lab_records::{
    claims::spectrum::{Emits, Need, Spectrum},
    journal::{AirtimeChange, AirtimePhase, BoardEventKind},
    router::{CAPTURE_OCTETS, RouterAccessCategory, RouterOperation},
    spans,
    station::StationJoined,
};
use oer_lab_router::{
    channel::StationChannel,
    client,
    mac::Mac,
    router::{self, Profile},
    ssh::{Remote, Ssh},
    station::{
        self,
        airtime::{self, AccessCategory, Limit},
        held, shared, stream,
    },
    station_wpa2,
};
use oer_lab_station::client::crowd::{MOST, Members, join as join_many};
use oer_lab_station::client::{Client, Member, join};
use serde::Serialize;

use crate::service::OperationIo;

type Result<T> = std::result::Result<T, String>;

/// How long an observer looks at its stop flag between checks.
const POLL: Duration = Duration::from_millis(100);

/// Print the router's time since the epoch, seconds and nanoseconds: its `date` knows whole
/// seconds alone.
pub(crate) const TIME: &str =
    "ucode -e 'let now = clock(); print(now[0], \" \", now[1], \"\\n\")'\n";

/// The router the stand file names, and its AP.
pub(crate) struct Fixture {
    pub(crate) ssh: Ssh,
    pub(crate) radio: String,
    ap_section: String,
    pub(crate) interface: String,
    /// The channels the stand may use on it.
    pub(crate) channels: Vec<u8>,
    /// The modes the stand names for its radio.
    phys: Vec<String>,
}

pub(crate) fn fixture(parent: oer_host_os_process::Parent, stand: &Stand) -> Result<Fixture> {
    let router = stand
        .router
        .as_ref()
        .ok_or("the stand file names no [router]")?;
    if router.kind != "open-wrt" {
        return Err(format!(
            "the stand file's [router] is `{}`; the service drives `open-wrt`",
            router.kind
        ));
    }
    Ok(Fixture {
        ssh: Ssh::new(parent, router.ssh_target.expose())?,
        radio: router.radio.clone(),
        ap_section: router.ap_section.clone(),
        interface: router.wireless_interface.expose().to_owned(),
        channels: router.channels.clone(),
        phys: router.phys.clone(),
    })
}

fn mac(text: &str) -> Result<Mac> {
    Mac::parse(text).ok_or_else(|| "not a unicast MAC".to_owned())
}

fn json(value: impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// Run `operation` on the router of `stand`; a change of the router's
/// airtime limits goes into `journal`; `ssh` starts under `parent`.
pub(crate) fn run(
    parent: oer_host_os_process::Parent,
    operation: &RouterOperation,
    stand: &Stand,
    io: &OperationIo,
    journal: &Journal,
) -> Result<serde_json::Value> {
    let mut router = fixture(parent, stand)?;
    let execute = |ssh: &Ssh| {
        let ssh = ssh.parallel();
        move |script: &str| ssh.output(script, Duration::from_secs(30))
    };
    match operation {
        RouterOperation::ApplyStationProfile {
            ssid,
            passphrase,
            password_identifier,
            channel,
            format,
            security,
            coexistence,
            forward_host,
            told,
        } => {
            if !router.channels.contains(channel) {
                return Err(format!(
                    "channel {channel} is not among the router's channels {:?} in the stand file",
                    router.channels
                ));
            }
            let channel = StationChannel::new(*channel, *format)?;
            let profile = Profile::station(
                &router.radio,
                &router.ap_section,
                &router.interface,
                channel,
                &router::Station {
                    ssid,
                    passphrase,
                    password_identifier: password_identifier.as_deref(),
                    security: *security,
                    coexistence: *coexistence,
                },
            )?;
            router::admit(
                &mut router.ssh,
                (&router.radio, &router.ap_section),
                channel,
                &router.phys,
            )?;
            let profile = match forward_host {
                Some(host) => profile.forwarding_host(*host),
                None => profile,
            };
            let profile = match told {
                Some(network) => profile.telling(network)?,
                None => profile,
            };
            let applied = router::apply(&mut router.ssh, &profile)?;
            router::runs(&mut router.ssh, &profile)?;
            router::tells(&mut router.ssh, &profile, &applied)?;
            json(applied.describe())
        }
        RouterOperation::Join {
            profile,
            forward_host,
        } => {
            let client = Client::new(profile)?;
            if !router.channels.contains(&profile.channel) {
                return Err(format!(
                    "channel {} is not among the router's channels {:?} in the stand file",
                    profile.channel, router.channels
                ));
            }
            // What a client that was cut left there, its rules among it.
            router.ssh.run(&client::leave_script())?;
            let mut rules = router.ssh.parallel();
            let mut member = Membership {
                io,
                stands: |joined: &StationJoined| match forward_host {
                    Some(host) => rules
                        .run(&client::forward_script(
                            *host,
                            joined.address,
                            joined.access_point,
                        ))
                        .map(drop)
                        .map_err(|error| format!("the host's way to the access point: {error}")),
                    None => Ok(()),
                },
            };
            let left = join(
                &mut router.ssh,
                &client::place(&router.radio)?,
                &client,
                &mut member,
            );
            let clean = router.ssh.run(&client::leave_script());
            match (left, clean) {
                (Ok(left), Ok(_)) => json(left),
                (Err(why), Ok(_)) => Err(why),
                (Ok(_), Err(error)) => {
                    Err(format!("the client's rules were not taken away: {error}"))
                }
                (Err(why), Err(error)) => Err(format!(
                    "{why}; the client's rules were not taken away: {error}"
                )),
            }
        }
        RouterOperation::JoinMany {
            profile,
            clients,
            held,
            forward_host,
        } => {
            let client = Client::new(profile)?;
            if !router.channels.contains(&profile.channel) {
                return Err(format!(
                    "channel {} is not among the router's channels {:?} in the stand file",
                    profile.channel, router.channels
                ));
            }
            router.ssh.run(&client::many_leave_script())?;
            let crowd = client::crowd(&router.radio)?;
            let mut rules = router.ssh.parallel();
            let mut members = Membership {
                io,
                stands: |joined: &[StationJoined]| {
                    if let Some(rate) = held {
                        for (number, _) in (0..).zip(joined) {
                            held::hold_rate(&mut rules, &crowd.interface(number), *rate)?;
                        }
                    }
                    match forward_host {
                        Some(host) => rules
                            .run(&client::forward_many_script(*host, joined))
                            .map(drop)
                            .map_err(|error| {
                                format!("the host's way to the access point: {error}")
                            }),
                        None => Ok(()),
                    }
                },
            };
            let left = join_many(&mut router.ssh, &crowd, (&client, *clients), &mut members);
            let clean = router.ssh.run(&client::many_leave_script());
            match (left, clean) {
                (Ok(left), Ok(_)) => json(left),
                (Err(why), Ok(_)) => Err(why),
                (Ok(_), Err(error)) => {
                    Err(format!("the clients' rules were not taken away: {error}"))
                }
                (Err(why), Err(error)) => Err(format!(
                    "{why}; the clients' rules were not taken away: {error}"
                )),
            }
        }
        RouterOperation::LeaveOne { client: number } => {
            if *number >= MOST {
                return Err(format!("client {number} is none of {}", MOST));
            }
            router
                .ssh
                .run(&client::crowd(&router.radio)?.one_leaves_script(*number))?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::StopAccessPoint => {
            router::stop(&mut router.ssh, &router.radio, &router.interface)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::EndToldNetwork => {
            router::end_told(&mut router.ssh)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::VanishAccessPoint => {
            router::vanish(&mut router.ssh, &router.interface)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::StartAccessPoint => {
            let Fixture {
                ssh,
                radio,
                ap_section,
                interface,
                ..
            } = &mut router;
            router::start(ssh, radio, ap_section, interface)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::VerifyObservationTools => {
            station_wpa2::verify_observation_tools(&mut router.ssh)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::GroupRekeySeconds => json(
            station_wpa2::group_rekey(&mut router.ssh, &router.radio, &router.interface)?
                .map(spans::seconds::of),
        ),
        RouterOperation::Station { mac: station } => json(station::station(
            &mut router.ssh,
            &router.interface,
            mac(station)?,
        )?),
        RouterOperation::StationLink { mac: station } => json(station::link::link(
            &mut router.ssh,
            &router.interface,
            mac(station)?,
        )?),
        RouterOperation::Lease { mac: station } => {
            json(station::lease(&mut router.ssh, mac(station)?)?)
        }
        RouterOperation::Ping { address, count } => {
            json(station::ping(&router.ssh, *address, *count)?)
        }
        RouterOperation::ForgetStation { address } => json(station_wpa2::refresh_neighbor(
            execute(&router.ssh),
            station::network::BRIDGE,
            *address,
            |_| {},
        )?),
        RouterOperation::Deauthenticate { mac: station } => {
            station_wpa2::deauthenticate(execute(&router.ssh), &router.interface, mac(station)?)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::StationDhcp { serve } => Ok(serde_json::json!({
            "serving": station::network::serve_dhcp(&mut router.ssh, *serve)?,
        })),
        RouterOperation::StationNames { serve } => Ok(serde_json::json!({
            "serving": station::network::serve_names(&mut router.ssh, *serve)?,
        })),
        RouterOperation::StationUnreached { address, seconds } => {
            let lasts = Duration::from_secs((*seconds).into());
            station::network::unreach(&mut router.ssh, *address, lasts)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::StationReached => {
            station::network::reach(&mut router.ssh)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::PrepareNetwork => json(station::network::prepare(&mut router.ssh)?),
        RouterOperation::VerifyNetwork { before } => {
            station::network::verify(&mut router.ssh, (&router.interface, None), before, None)?;
            Ok(serde_json::Value::Null)
        }
        RouterOperation::CaptureEchoes { address, count } => {
            let capture =
                stream::Capture::start_peer(&router.ssh, &router.interface, *address, *count)?;
            wait(io);
            let (echoes, ended) = capture.finish()?;
            Ok(serde_json::json!({
                "ended": ended,
                "echoes": echoes
                    .iter()
                    .map(|echo| serde_json::json!({
                        "at_us": echo.at_us,
                        "source": echo.source,
                        "destination": echo.destination,
                        "reply": echo.reply,
                        "identifier": echo.identifier,
                        "sequence": echo.sequence,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        RouterOperation::Departure { mac: station } => {
            let departure = stream::Departure::start(&router.ssh, mac(station)?)?;
            wait(io);
            json(departure.finish()?.to_string())
        }
        RouterOperation::SetAirtimeLimit {
            ac,
            low_us,
            high_us,
            station,
        } => {
            let station = station.as_deref().map(mac).transpose()?;
            let owner = io.owner.clone();
            json(airtime::set_recorded(
                &mut router.ssh,
                &router.radio,
                category(*ac),
                Limit {
                    low: Duration::from_micros((*low_us).into()),
                    high: Duration::from_micros((*high_us).into()),
                },
                station.map(|station| (router.interface.as_str(), station)),
                &mut |entry| record(journal, owner.clone(), entry),
            )?)
        }
        RouterOperation::MonitorCapture {
            channel,
            width,
            octets,
        } => {
            let on = Ghz2_4Channel::new(*channel, monitor::width(*width))
                .map_err(|error| error.to_string())?;
            beside_a_run(on, &io.air)?;
            let kept = monitor::Kept::new(*octets).ok_or_else(|| {
                format!("{octets} octets of a frame do not hold its headers, {CAPTURE_OCTETS} do")
            })?;
            let mut host = monitor::shell::ShellHost::new(
                router.ssh.parallel(),
                monitor::shell::Radio {
                    phy: format!("phy=$(iwinfo nl80211 phyname {})", quote(&router.radio)?),
                    time: TIME,
                },
            );
            let mut sink = Capture { io };
            json(monitor::capture(
                &mut host,
                on,
                kept,
                &mut sink,
                &monitor::HostClock,
            )?)
        }
        RouterOperation::HoldRate { rate } => {
            let mut back = router.ssh.parallel();
            let interface = router.interface.as_str();
            held_while(
                || held::hold_rate(&mut router.ssh, interface, *rate),
                || told_to_stop(io),
                || held::free_rate(&mut back, interface),
            )
        }
        RouterOperation::LimitPower { dbm } => {
            let mut back = router.ssh.parallel();
            let (radio, interface) = (router.radio.as_str(), router.interface.as_str());
            let before = held::power(&mut router.ssh, interface)?;
            held_while(
                || held::limit_power(&mut router.ssh, radio, interface, *dbm),
                || told_to_stop(io),
                || held::free_power(&mut back, radio, interface, before),
            )
        }
        RouterOperation::CountSharedPpdus => {
            let before = shared::begins(&mut router.ssh, &router.radio)?;
            told_to_stop(io);
            json(shared::ends(&mut router.ssh, &router.radio, before)?)
        }
        RouterOperation::AirtimeLimits { mac: station } => {
            let station = station.as_deref().map(mac).transpose()?;
            json(airtime::read(
                &mut router.ssh,
                &router.radio,
                station.map(|station| (router.interface.as_str(), station)),
            )?)
        }
    }
}

/// A capture listens where a run is, and nowhere else: `channel` lies in one of the ranges of
/// the `air` that leases claim. The router's own channels, which the stand file names, are its
/// access point's.
///
/// # Errors
/// No run holds that channel.
pub(crate) fn beside_a_run(channel: Ghz2_4Channel, air: &[Spectrum]) -> Result<()> {
    let listens = Spectrum::wifi(channel, Need::None, Emits::None);
    if air.iter().any(|range| range.holds(&listens)) {
        Ok(())
    } else {
        Err(format!(
            "no lease claims {}: a capture listens on the channel of the run it stands beside",
            describe(channel)
        ))
    }
}

/// A client's membership of a network: the operation's output says how it joined, and its stop ends it.
pub(crate) struct Membership<'a, F> {
    pub(crate) io: &'a OperationIo,
    /// What has to stand on the membership before its asker hears of it.
    pub(crate) stands: F,
}

impl<F: FnMut(&StationJoined) -> Result<()>> Member for Membership<'_, F> {
    fn joined(&mut self, joined: &StationJoined) -> Result<()> {
        (self.stands)(joined)?;
        told(self.io, joined)
    }

    fn cancelled(&self) -> bool {
        self.io.stop.load(Ordering::SeqCst)
    }
}

impl<F: FnMut(&[StationJoined]) -> Result<()>> Members for Membership<'_, F> {
    fn joined(&mut self, joined: &[StationJoined]) -> Result<()> {
        (self.stands)(joined)?;
        told(self.io, joined)
    }

    fn cancelled(&self) -> bool {
        self.io.stop.load(Ordering::SeqCst)
    }
}

/// How it joined is the operation's output, and then its asker hears that it stands.
fn told(io: &OperationIo, joined: &(impl serde::Serialize + ?Sized)) -> Result<()> {
    let told = serde_json::to_vec(joined).map_err(|error| error.to_string())?;
    io.output.try_write(&told)?;
    io.output.ready();
    Ok(())
}

/// The capture's stream: the operation's output, which refuses what its
/// client does not take, and its readiness (`Reply::Ready`); the
/// operation's stop is the cancellation.
pub(crate) struct Capture<'a> {
    pub(crate) io: &'a OperationIo,
}

impl monitor::Sink for Capture<'_> {
    /// The capture listens: the client hears it apart from the pcap bytes.
    fn ready(&mut self) {
        self.io.output.ready();
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.io.output.try_write(bytes)
    }

    fn cancelled(&self) -> bool {
        self.io.stop.load(Ordering::SeqCst)
    }
}

fn category(ac: RouterAccessCategory) -> AccessCategory {
    match ac {
        RouterAccessCategory::Vo => AccessCategory::Vo,
        RouterAccessCategory::Vi => AccessCategory::Vi,
        RouterAccessCategory::Be => AccessCategory::Be,
        RouterAccessCategory::Bk => AccessCategory::Bk,
    }
}

/// A limit as the journal keeps it: its low and high microseconds.
fn recorded(limit: Limit) -> [u64; 2] {
    [spans::micros::of(limit.low), spans::micros::of(limit.high)]
}

/// Journal one phase of a change of the router's airtime limits under
/// `owner`.
fn record(journal: &Journal, owner: String, entry: &airtime::Record<'_>) -> Result<()> {
    journal
        .record_by(
            owner,
            None,
            BoardEventKind::RouterAirtimeLimit {
                phase: match entry.phase {
                    airtime::Phase::Intended => AirtimePhase::Intended,
                    airtime::Phase::Confirmed => AirtimePhase::Confirmed,
                    airtime::Phase::Unconfirmed => AirtimePhase::Unconfirmed,
                },
                changes: entry
                    .changes
                    .iter()
                    .map(|change| AirtimeChange {
                        ac: change.ac.label().to_ascii_lowercase(),
                        before: recorded(change.before),
                        after: recorded(change.after),
                    })
                    .collect(),
                station: entry.station,
                restored: entry.restored,
                reason: entry.reason.map(str::to_owned),
            },
        )
        .map(|appended| crate::service::report_appended(journal.path(), appended))
        .map_err(|error| error.to_string())
}

/// The owner the end state's journal entries name.
const END_STATE: &str = "lab-service";

/// Return the radio's airtime limits to mac80211's defaults, confirmed by
/// reading them back, and journal each category that changed.
fn restore_airtime(router: &mut Fixture, journal: &Journal) -> Result<()> {
    // Without mac80211's file no lease could have set them.
    if !airtime::present(&mut router.ssh, &router.radio)? {
        return Ok(());
    }
    airtime::restore_recorded(&mut router.ssh, &router.radio, &mut |entry| {
        record(journal, END_STATE.to_owned(), entry)
    })?;
    Ok(())
}

/// `begins`, `stands` until the stop, and `ends`, which is made whatever became of the beginning: a script that failed may
/// have done its work.
fn held_while(
    begins: impl FnOnce() -> Result<()>,
    stands: impl FnOnce(),
    ends: impl FnOnce() -> Result<()>,
) -> Result<serde_json::Value> {
    let begun = begins();
    if begun.is_ok() {
        stands();
    }
    match (begun, ends()) {
        (Ok(()), Ok(())) => Ok(serde_json::Value::Null),
        (Err(why), Ok(())) | (Ok(()), Err(why)) => Err(why),
        (Err(why), Err(also)) => Err(format!("{why}; {also}")),
    }
}

/// Tell the client that what it asked for stands, and wait for the stop.
fn told_to_stop(io: &OperationIo) {
    io.output.ready();
    wait(io);
}

/// Wait until the operation is told to stop.
fn wait(io: &OperationIo) {
    while !io.stop.load(Ordering::SeqCst) {
        std::thread::park_timeout(POLL);
    }
}

/// How long the router's AP may take to go down after `wifi reload`.
const AP_DOWN: Duration = Duration::from_secs(20);

/// Park the router: its end state after a lease is the stand's AP section
/// disabled, no client of ours with its rules, no `hostapd_options` line of ours on its radio, no limit of its power and no count of ours in its driver, the rest of its configuration kept, and no wireless interface
/// on its radio's PHY, so it does not radiate between leases: one netifd
/// does not own, as a monitor a run added, is removed. A run's profile
/// enables the section again. Its radio's airtime limits return to
/// mac80211's defaults, journaled in `journal`. Both are attempted
/// whatever the other's outcome; the end state is confirmed only when both
/// are.
pub(crate) fn park(
    parent: oer_host_os_process::Parent,
    stand: &Stand,
    journal: &Journal,
) -> Result<()> {
    let mut router = fixture(parent, stand)?;
    let quiet = quiet(&mut router);
    let airtime = restore_airtime(&mut router, journal);
    end_state(quiet, airtime)
}

/// The end state is confirmed only when the radio is quiet and its airtime
/// limits are restored; each failure keeps its reason.
fn end_state(quiet: Result<()>, airtime: Result<()>) -> Result<()> {
    match (quiet, airtime) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(format!("its airtime limits: {error}")),
        (Err(quiet), Err(airtime)) => Err(format!("{quiet}; its airtime limits: {airtime}")),
    }
}

/// The AP section disabled and no interface on the radio's PHY.
fn quiet(router: &mut Fixture) -> Result<()> {
    // A client that was cut: its program would outlive its interface, and its rules both.
    router.ssh.run(&client::leave_script())?;
    router.ssh.run(&client::many_leave_script())?;
    router
        .ssh
        .run(&router::park_script(&router.radio, &router.ap_section)?)?;
    // A limit of its power that was cut: the radio keeps it without an interface.
    held::own_power(&mut router.ssh, &router.radio)?;
    // A count that was cut: the driver counts on without an interface.
    shared::stops(&mut router.ssh, &router.radio)?;
    let radio = quote(&router.radio)?;
    // The radio's PHY index, then every interface: `iw dev` lists nothing
    // for a PHY without interfaces, so only the script's exit, which `run`
    // checks, tells that from a failure.
    let interfaces = format!(
        "set -e\nphy=$(iwinfo nl80211 phyname {radio})\n\
         cat \"/sys/class/ieee80211/$phy/index\"\niw dev\n"
    );
    let started = std::time::Instant::now();
    loop {
        let status = router.ssh.run("ubus call network.wireless status")?;
        let listing = router.ssh.run(&interfaces)?;
        let running = match radiating(&status, &listing, &router.radio)? {
            Radio::Quiet => return Ok(()),
            Radio::Pending => "its radio's reload is still pending".to_owned(),
            Radio::Interfaces(names) => {
                router.ssh.run(&removal(&names)?)?;
                format!("its radio still has the interfaces {}", names.join(", "))
            }
        };
        if started.elapsed() >= AP_DOWN {
            return Err(format!(
                "{running} {} s after the AP section was disabled",
                AP_DOWN.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The script that removes `names`, wherever they still are: the next look
/// tells what stayed.
fn removal(names: &[String]) -> Result<String> {
    names.iter().try_fold(String::new(), |script, name| {
        let name = quote(name)?;
        Ok(format!("{script}iw dev {name} del 2>/dev/null || true\n"))
    })
}

/// What the router's radio does, as its views tell.
#[derive(Debug, PartialEq)]
enum Radio {
    /// netifd applied its configuration and the radio's PHY has no
    /// interface: nothing on it can transmit.
    Quiet,
    /// netifd has not finished applying its configuration.
    Pending,
    /// The radio's PHY has these interfaces, whatever their type: a
    /// station scans and associates, a monitor can inject.
    Interfaces(Vec<String>),
}

/// Judge the router's radio `radio` from netifd's `status` (`ubus call
/// network.wireless status`) and `listing`: the radio's PHY index on its
/// first line, then `iw dev`'s listing of every interface.
fn radiating(status: &str, listing: &str, radio: &str) -> Result<Radio> {
    let status: serde_json::Value = serde_json::from_str(status)
        .map_err(|error| format!("the router's wireless status is not JSON: {error}"))?;
    let state = status
        .get(radio)
        .ok_or_else(|| format!("the router's wireless status names no radio {radio}"))?;
    if state.get("pending").and_then(serde_json::Value::as_bool) != Some(false) {
        return Ok(Radio::Pending);
    }
    let (index, interfaces) = listing.split_once('\n').unwrap_or((listing, ""));
    let index: u32 = index
        .trim()
        .parse()
        .map_err(|_| format!("the router named no PHY index for {radio}: `{index}`"))?;
    let on_phy = phy_interfaces(interfaces, index)?;
    Ok(if on_phy.is_empty() {
        Radio::Quiet
    } else {
        Radio::Interfaces(on_phy)
    })
}

/// The interfaces `iw dev` lists on PHY `index`; an error for a listing it
/// cannot read.
fn phy_interfaces(listing: &str, index: u32) -> Result<Vec<String>> {
    let mut phy = None;
    let mut found = Vec::new();
    for line in listing
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Some(number) = line.strip_prefix("phy#") {
            phy = Some(
                number
                    .parse::<u32>()
                    .map_err(|_| format!("`iw dev` printed an unknown PHY `{line}`"))?,
            );
        } else if let Some(name) = line.strip_prefix("Interface ") {
            match phy {
                Some(phy) if phy == index => found.push(name.trim().to_owned()),
                Some(_) => {}
                None => return Err(format!("`iw dev` listed {name} under no PHY")),
            }
        } else if phy.is_none() {
            return Err(format!("`iw dev` printed `{line}` before any PHY"));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use oer_lab_capture::channel::ChannelWidth;

    #[test]
    fn the_router_listens_on_a_run_s_channel_and_on_no_other() {
        let on = |primary, width| Ghz2_4Channel::new(primary, width).unwrap();
        let wide = on(9, ChannelWidth::Mhz40Above);
        let run = Spectrum::wifi(wide, Need::Strict, Emits::Normal);
        for within in [
            wide,
            on(13, ChannelWidth::Mhz40Below),
            on(9, ChannelWidth::Mhz20),
        ] {
            assert_eq!(beside_a_run(within, &[run]), Ok(()));
        }
        for (outside, air) in [
            (wide, vec![]),
            (on(1, ChannelWidth::Mhz20), vec![run]),
            (on(8, ChannelWidth::Mhz40Above), vec![run]),
        ] {
            let refusal = beside_a_run(outside, &air).unwrap_err();
            assert!(refusal.contains("no lease claims channel"), "{refusal}");
        }
    }

    #[test]
    fn the_end_state_needs_a_quiet_radio_and_restored_airtime_limits() {
        assert_eq!(end_state(Ok(()), Ok(())), Ok(()));
        let quiet = end_state(Err("loud".into()), Ok(())).unwrap_err();
        assert_eq!(quiet, "loud");
        let airtime = end_state(Ok(()), Err("stuck".into())).unwrap_err();
        assert!(airtime.contains("airtime") && airtime.contains("stuck"));
        let both = end_state(Err("loud".into()), Err("stuck".into())).unwrap_err();
        assert!(both.contains("loud") && both.contains("stuck"));
    }

    #[test]
    fn a_stray_interface_goes_by_its_quoted_name_and_a_gone_one_is_no_failure() {
        assert_eq!(
            removal(&["mon0".to_owned(), "phy0-sta0".to_owned()]).unwrap(),
            "iw dev mon0 del 2>/dev/null || true\niw dev phy0-sta0 del 2>/dev/null || true\n"
        );
        assert_eq!(
            removal(&["a b".to_owned()]).unwrap(),
            "iw dev 'a b' del 2>/dev/null || true\n"
        );
    }

    const SETTLED: &str = r#"{"radio0":{"up":true,"pending":false,"interfaces":[]}}"#;
    const IW: &str = "phy#1\n\tInterface phy1-ap0\n\t\ttype AP\n\
                      phy#0\n\tInterface phy0-sta0\n\t\tifindex 9\n\t\ttype managed\n";

    #[test]
    fn the_radio_is_quiet_only_without_any_interface_on_its_phy() {
        // As on the parked router: no interface at all.
        assert_eq!(radiating(SETTLED, "0\n", "radio0"), Ok(Radio::Quiet));
        // A station on the radio's PHY scans and associates.
        assert_eq!(
            radiating(SETTLED, &format!("0\n{IW}"), "radio0"),
            Ok(Radio::Interfaces(vec!["phy0-sta0".to_owned()]))
        );
        // The other radio's AP is another PHY.
        assert_eq!(
            radiating(
                SETTLED,
                "0\nphy#1\n\tInterface phy1-ap0\n\t\ttype AP\n",
                "radio0"
            ),
            Ok(Radio::Quiet)
        );
        assert_eq!(
            radiating(r#"{"radio0":{"pending":true}}"#, "0\n", "radio0"),
            Ok(Radio::Pending)
        );
        // Without a pending flag nothing tells the reload ended.
        assert_eq!(
            radiating(r#"{"radio0":{}}"#, "0\n", "radio0"),
            Ok(Radio::Pending)
        );
    }

    #[test]
    fn a_view_that_does_not_answer_is_an_error_never_a_quiet_radio() {
        assert!(radiating("", "0\n", "radio0").is_err(), "no status");
        assert!(radiating(r#"{"radio1":{"pending":false}}"#, "0\n", "radio0").is_err());
        assert!(radiating(SETTLED, "", "radio0").is_err(), "no PHY index");
        assert!(radiating(SETTLED, "0\ncommand failed: No such device", "radio0").is_err());
        assert!(radiating(SETTLED, "0\nphy#x\n", "radio0").is_err());
    }

    /// What was begun is ended also where the beginning failed, and a client is told only of one that stands.
    #[test]
    fn what_is_held_is_given_back_whatever_became_of_it() {
        let refused = || Err("refused".to_owned());
        for begins in [true, false] {
            for ends in [true, false] {
                let (stood, ended) = (Cell::new(false), Cell::new(false));
                let answer = held_while(
                    || if begins { Ok(()) } else { refused() },
                    || stood.set(true),
                    || {
                        ended.set(true);
                        if ends { Ok(()) } else { refused() }
                    },
                );
                assert!(ended.get());
                assert_eq!(stood.get(), begins);
                assert_eq!(answer.is_ok(), begins && ends);
            }
        }
    }
}
