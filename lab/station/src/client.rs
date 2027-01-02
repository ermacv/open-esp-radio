//! One membership of a network, from its joining to its leaving: `wpa_supplicant` on an interface of its own, an
//! address there and the way to the access point.

use core::net::Ipv4Addr;
use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader};
use std::process::ChildStdout;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use oer_host_os_process::deadline::Deadline;
use oer_host_os_process::owned::Child;
use oer_lab_capture::Machine;
use oer_lab_capture::channel::{ChannelWidth, Ghz2_4Channel, Tuned};
use oer_lab_records::router::RouterChannelWidth;
use oer_lab_records::station::{
    StationAddress, StationJoined, StationLeft, StationPower, StationProfile, StationSecurity,
    StationTells, StationTried,
};

use crate::Result;

pub mod crowd;

/// How long it may take to join: the network may have come up a moment ago.
const JOINS: Duration = Duration::from_secs(30);
/// How long the program may take to end after it was told to.
const ENDS: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(200);
/// The table of routes of a client whose machine has another way to the same network, and the place of its rule.
const TABLE: u32 = 10_232;
const RULE: u32 = 1_000;
/// The longest stretch of the program's lines that is kept.
const SAID: usize = 64;

/// The network to join, checked.
pub struct Client {
    ssid: String,
    passphrase: String,
    password_identifier: Option<String>,
    channel: Ghz2_4Channel,
    security: StationSecurity,
    address: StationAddress,
    power: StationPower,
    tells: StationTells,
}

impl core::fmt::Debug for Client {
    /// Without the passphrase.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Client({:?}, {:?})", self.channel, self.security)
    }
}

impl Client {
    /// # Errors
    /// A value that no such network has, or that would be another line of the program's file.
    pub fn new(profile: &StationProfile) -> Result<Self> {
        let StationProfile {
            ssid,
            passphrase,
            password_identifier,
            channel,
            security,
            address,
            power,
            tells,
        } = profile;
        if !(1..=32).contains(&ssid.len()) {
            return Err(format!("the SSID is {} bytes, not 1 to 32", ssid.len()));
        }
        if !(8..=63).contains(&passphrase.len())
            || !passphrase.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
        {
            return Err("the passphrase must be 8 to 63 printable ASCII bytes".to_owned());
        }
        if let Some(identifier) = password_identifier {
            let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
            if !(1..=32).contains(&identifier.len()) || !identifier.bytes().all(plain) {
                return Err(
                    "a password's identifier is 1 to 32 letters, digits, `.`, `_` and `-`"
                        .to_owned(),
                );
            }
            if matches!(
                security,
                StationSecurity::Wpa2 | StationSecurity::Wpa2Unprotected
            ) {
                return Err("a password has an identifier in SAE alone".to_owned());
            }
        }
        let channel = match Ghz2_4Channel::mhz20(*channel) {
            Ok(on) if on.primary() <= 13 => on,
            Ok(_) | Err(_) => return Err(format!("{channel} is no channel among 1 to 13")),
        };
        if let StationAddress::Static {
            address,
            prefix,
            access_point,
        } = address
            && (!(8..=30).contains(prefix)
                || network(*address, *prefix) != network(*access_point, *prefix)
                || address == access_point)
        {
            return Err(format!(
                "{address}/{prefix} and {access_point} are no two stations of one network"
            ));
        }
        Ok(Self {
            ssid: ssid.clone(),
            passphrase: passphrase.clone(),
            password_identifier: password_identifier.clone(),
            channel,
            security: *security,
            address: *address,
            power: *power,
            tells: *tells,
        })
    }

    pub const fn channel(&self) -> Ghz2_4Channel {
        self.channel
    }

    /// The program's file.
    fn configuration(&self) -> String {
        let ssid = self
            .ssid
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let megahertz = self.channel.center_frequency().mhz();
        let passphrase = &self.passphrase;
        // 2: also where the driver does not say that it knows of it, for the program alone reads the elements.
        //
        // SOURCE: `wpa_supplicant` 2.12, `wpa_supplicant.conf`, `rsn_overriding`: 0 is its default.
        let overriding = match self.security {
            StationSecurity::Wpa3Overriding => "rsn_overriding=2\n",
            StationSecurity::Wpa2 | StationSecurity::Wpa2Unprotected | StationSecurity::Wpa3 => "",
        };
        let joins = match self.security {
            StationSecurity::Wpa2 => {
                format!("key_mgmt=WPA-PSK WPA-PSK-SHA256\npsk=\"{passphrase}\"\nieee80211w=1")
            }
            StationSecurity::Wpa2Unprotected => {
                format!("key_mgmt=WPA-PSK\npsk=\"{passphrase}\"\nieee80211w=0")
            }
            StationSecurity::Wpa3 | StationSecurity::Wpa3Overriding => {
                let identifier = match &self.password_identifier {
                    Some(identifier) => format!("sae_password_id=\"{identifier}\"\n"),
                    None => String::new(),
                };
                format!("key_mgmt=SAE\nsae_password=\"{passphrase}\"\n{identifier}ieee80211w=2")
            }
        };
        format!(
            "{overriding}sae_pwe=2\nnetwork={{\nssid={ssid}\nscan_ssid=1\nscan_freq={megahertz}\nfreq_list={megahertz}\n\
             proto=RSN\npairwise=CCMP\ngroup=CCMP\n{joins}\n}}\n"
        )
    }
}

fn network(address: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    let host = u32::MAX.checked_shr(prefix.into()).unwrap_or(0);
    Ipv4Addr::from_bits(address.to_bits() & !host)
}

/// Which way a packet to the client's network takes on its machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Routing {
    /// The client's interface, for whoever sends it.
    Shared,
    /// The client's interface where it goes out from the client's address, and the machine's own way else: the wired
    /// host reaches the router's station network by its cable, and keeps doing so.
    Apart,
}

/// Where a client is on its machine: each a word of the shell but `phy`.
pub struct Place {
    /// Shell that sets `phy` to the radio's PHY.
    pub phy: String,
    /// The interface, which the client makes and takes away.
    pub interface: String,
    /// The directory of its files, which it makes and takes away.
    pub directory: String,
    /// BusyBox's `udhcpc`.
    pub dhcp: String,
    pub routing: Routing,
}

impl Place {
    fn start_script(&self, client: &Client) -> String {
        format!(
            "set -e\n{phy}\numask 077\nrm -rf {directory}\nmkdir {directory}\n\
             cat > {directory}/client.conf <<'OER_CLIENT'\n{file}OER_CLIENT\n\
             cat > {directory}/lease <<'OER_LEASE'\n#!/bin/sh\n\
             test \"$1\" != bound || echo \"bound $ip/$mask $serverid\"\nOER_LEASE\nchmod 700 {directory}/lease\n\
             iw phy \"$phy\" interface add {interface} type managed\n\
             echo 1 > /proc/sys/net/ipv6/conf/{interface}/disable_ipv6\n\
             ip link set {interface} up\niw dev {interface} set power_save {power}\n\
             echo $$ > {directory}/pid\nexec wpa_supplicant{tells} -i {interface} -c {directory}/client.conf\n",
            phy = self.phy,
            directory = self.directory,
            interface = self.interface,
            file = client.configuration(),
            // Its debug level, at which it says each key by its identifier, and `[REMOVED]` in a key's place.
            tells = match client.tells {
                StationTells::Events => "",
                StationTells::Keys => " -d",
            },
            power = match client.power {
                StationPower::Awake => "off",
                StationPower::Saves => "on",
            },
        )
    }

    /// Give it `address`, and see that a packet from it to `access_point` takes the radio: a machine with another link
    /// into the same network answers and sends over that one.
    fn address_script(&self, address: Ipv4Addr, prefix: u8, access_point: Ipv4Addr) -> String {
        let interface = &self.interface;
        let add = match self.routing {
            Routing::Shared => format!("ip address add {address}/{prefix} dev {interface}\n"),
            Routing::Apart => format!(
                "ip address add {address}/{prefix} dev {interface} noprefixroute\n\
                 ip route add {}/{prefix} dev {interface} src {address} table {TABLE}\n\
                 ip rule add from {address} table {TABLE} pref {RULE}\n",
                network(address, prefix)
            ),
        };
        format!(
            "set -e\n{add}\
             case \"$(ip -4 route get {access_point} from {address}) \" in *\" dev {interface} \"*) ;; *) \
             echo 'another link of this machine leads to the access point' >&2; exit 6;; esac\n"
        )
    }

    /// Print the interface's channel line, its packets sent and received, and whether its link is protected.
    fn look_script(&self) -> String {
        format!(
            "set -e\niw dev {0} info | grep '^[[:space:]]*channel '\n\
             cat /sys/class/net/{0}/statistics/tx_packets /sys/class/net/{0}/statistics/rx_packets\n\
             iw dev {0} station dump | grep 'MFP:'\n",
            self.interface
        )
    }

    /// Take away whatever a client left here, one that was cut among them: the program first, which tells the access
    /// point. Where there is nothing it does nothing.
    pub fn leave_script(&self) -> String {
        // An ended program whose parent has not asked for it yet still has its name, and no command line.
        let rule = match self.routing {
            Routing::Shared => String::new(),
            Routing::Apart => {
                format!("while ip rule del table {TABLE} 2>/dev/null; do :; done\n")
            }
        };
        format!(
            "runs() {{ test -n \"$pid\" && grep -q wpa_supplicant /proc/\"$pid\"/cmdline 2>/dev/null; }}\n\
             pid=$(cat {directory}/pid 2>/dev/null) || true\n\
             if runs; then kill -TERM \"$pid\"; for i in 1 2 3; do runs || break; sleep 1; done\n\
             if runs; then kill -KILL \"$pid\"; sleep 1; fi; fi\n\
             if runs; then echo 'the client did not end' >&2; exit 7; fi\n\
             {rule}if test -e {directory}; then\n\
             test ! -e /sys/class/net/{interface} || iw dev {interface} del || exit 1\n\
             rm -rf {directory}; fi\n",
            directory = self.directory,
            interface = self.interface,
        )
    }
}

/// What the interface said of itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Look {
    width: RouterChannelWidth,
    sent: u64,
    received: u64,
    management_protected: bool,
}

fn look(text: &str) -> Result<Look> {
    let unread = || "the radio's interface is unreadable".to_owned();
    let mut lines = text.lines().map(str::trim);
    let mut line = || lines.next().ok_or_else(unread);
    let tuned = line()?.strip_prefix("channel ").and_then(Tuned::read);
    let width = match tuned {
        Some(Tuned::On(on)) => match on.width() {
            ChannelWidth::Mhz20 => RouterChannelWidth::Mhz20,
            ChannelWidth::Mhz40Above => RouterChannelWidth::Mhz40Above,
            ChannelWidth::Mhz40Below => RouterChannelWidth::Mhz40Below,
        },
        Some(Tuned::NoHt(_)) => RouterChannelWidth::Mhz20,
        Some(Tuned::Other(_)) | None => return Err(unread()),
    };
    let mut count = || line()?.parse().map_err(|_| unread());
    let (sent, received) = (count()?, count()?);
    let management_protected = match line()?.strip_prefix("MFP:").map(str::trim) {
        Some("yes") => true,
        Some("no") => false,
        Some(_) | None => return Err(unread()),
    };
    Ok(Look {
        width,
        sent,
        received,
        management_protected,
    })
}

/// The lease that `udhcpc` printed: the address, its network's bits, the server.
fn lease(text: &str) -> Result<(Ipv4Addr, u8, Ipv4Addr)> {
    let read = |line: &str| {
        let (own, server) = line.strip_prefix("bound ")?.split_once(' ')?;
        let (address, prefix) = own.split_once('/')?;
        let prefix = prefix.parse().ok().filter(|bits| (8..=30).contains(bits))?;
        Some((address.parse().ok()?, prefix, server.trim().parse().ok()?))
    };
    text.lines()
        .find_map(read)
        .ok_or_else(|| "the network's DHCP server gave no address".to_owned())
}

/// The program's events that say why a client is not in the network.
const REFUSALS: [&str; 5] = [
    "AUTH-REJECT",
    "ASSOC-REJECT",
    "SSID-TEMP-DISABLED",
    "DISCONNECTED",
    "NETWORK-NOT-FOUND",
];

/// The [`REFUSALS`] that the program told of, each once, without the names of the network and of anybody's hardware.
fn refusals(said: &[String]) -> Vec<String> {
    let mut told = Vec::new();
    for line in said {
        let Some((_, event)) = line.split_once("CTRL-EVENT-") else {
            continue;
        };
        let mut words = event.split_whitespace();
        let Some(name) = words.next() else { continue };
        if !REFUSALS.contains(&name) {
            continue;
        }
        let why =
            words.filter(|word| word.starts_with("reason=") || word.starts_with("status_code="));
        let event = std::iter::once(name)
            .chain(why)
            .collect::<Vec<_>>()
            .join(" ");
        if !told.contains(&event) {
            told.push(event);
        }
    }
    told
}

/// The program, and the reader of its lines, which ends with it.
struct Program {
    child: Child,
    said: JoinHandle<Told>,
}

/// What the program's lines told.
#[derive(Default)]
struct Told {
    /// The joins of each interface.
    joins: BTreeMap<String, u32>,
    /// The Key ID of the last IGTK.
    igtk: Option<u8>,
    /// Its last lines.
    said: Vec<String>,
}

/// The Key ID of the IGTK that the program says in `line` that it was given.
///
/// SOURCE: `wpa_supplicant` 2.12: `WPA: IGTK keyid %d pn %02x...`, at its debug level, as Message 3 or a renewal of the group's keys
/// has one. That its driver refused it is another line, and ends the association.
fn igtk_of(line: &str) -> Option<u8> {
    let (_, behind) = line.split_once("WPA: IGTK keyid ")?;
    behind.split_once(" pn ")?.0.parse().ok()
}

fn read(output: ChildStdout) -> Told {
    let mut told = Told::default();
    let mut said = std::collections::VecDeque::new();
    for line in BufReader::new(output)
        .lines()
        .map_while(core::result::Result::ok)
    {
        crowd::joined_by(&mut told.joins, &line);
        told.igtk = igtk_of(&line).or(told.igtk);
        if said.len() >= SAID {
            said.pop_front();
        }
        said.push_back(line);
    }
    told.said = said.into();
    told
}

impl Program {
    fn start(machine: &impl Machine, script: &str) -> Result<Self> {
        let mut child = machine.start(script)?;
        let output = child.take_stdout().ok_or("the client has no output")?;
        Ok(Self {
            child,
            said: std::thread::spawn(move || read(output)),
        })
    }

    fn ended(&mut self) -> Result<bool> {
        self.child
            .try_wait()
            .map(|status| status.is_some())
            .map_err(|error| error.to_string())
    }

    /// Behind [`Place::leave_script`]: what it said.
    fn end(mut self) -> Result<Told> {
        let ended = self
            .child
            .wait_until(Deadline::after(Instant::now(), ENDS))
            .map(drop)
            .map_err(|error| format!("the client's program did not end: {error}"));
        let stopped = self
            .child
            .stop()
            .map(drop)
            .map_err(|error| format!("the client's program did not end: {error}"));
        let said = self
            .said
            .join()
            .map_err(|_| "the reader of the client's lines panicked".to_owned())?;
        ended.and(stopped).map(|()| said)
    }
}

fn of_all(joins: &BTreeMap<String, u32>) -> u32 {
    joins
        .values()
        .fold(0, |all, joins| all.saturating_add(*joins))
}

/// What a client does for the whole of its membership, and asks meanwhile.
pub trait Member {
    /// It has joined and has its address. An error ends it.
    ///
    /// # Errors
    /// What stands on the membership could not be set up, or its asker is gone.
    fn joined(&mut self, joined: &StationJoined) -> Result<()>;
    fn cancelled(&self) -> bool;
}

/// Join by `client` at `place` of `machine`, whose radio is free, until `member` is cancelled, and leave.
///
/// # Errors
/// It did not join, had no address, or was ended by its program; or something of it is left.
pub fn join<M: Machine>(
    machine: &mut M,
    place: &Place,
    client: &Client,
    member: &mut impl Member,
) -> Result<StationLeft> {
    let mut program = Program::start(machine, &place.start_script(client))?;
    let stayed = stays(machine, place, client, &mut program, member);
    let left = machine.run(&place.leave_script());
    let ended = program.end();
    let told = match (&stayed, left, ended) {
        (_, Ok(_), Ok(told)) => told,
        (stayed, left, ended) => {
            let whys = [
                stayed.as_ref().err().cloned(),
                left.err()
                    .map(|why| format!("the client was not taken away: {why}")),
                ended.err(),
            ];
            return Err(whys.into_iter().flatten().collect::<Vec<_>>().join("; "));
        }
    };
    match stayed {
        Ok((sent, received)) => Ok(StationLeft {
            joins: of_all(&told.joins),
            sent,
            received,
            igtk: told.igtk,
        }),
        Err(why) => match refusals(&told.said) {
            told if told.is_empty() => Err(why),
            told => Err(format!("{why}; the client told of {}", told.join(", "))),
        },
    }
}

/// Try to join by `client` at `place` of `machine`, whose radio is free, for `lasts` or until `cancelled`, and leave. That
/// it was refused is the result.
///
/// # Errors
/// Its program did not run, or something of it is left.
pub fn tries<M: Machine>(
    machine: &mut M,
    place: &Place,
    client: &Client,
    lasts: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<StationTried> {
    let mut program = Program::start(machine, &place.start_script(client))?;
    let began = Instant::now();
    let ran = loop {
        match program.ended() {
            Ok(false) if began.elapsed() < lasts && !cancelled() => std::thread::sleep(POLL),
            Ok(false) => break Ok(()),
            Ok(true) => break Err("the client's program ended by itself".to_owned()),
            Err(why) => break Err(why),
        }
    };
    let left = machine.run(&place.leave_script()).map(drop);
    let ended = program.end();
    ran.and(left).and(ended).map(|told| StationTried {
        joins: of_all(&told.joins),
        refusals: refusals(&told.said),
    })
}

/// From the program's start until it is to end: the packets sent and received since it joined.
fn stays<M: Machine>(
    machine: &mut M,
    place: &Place,
    client: &Client,
    program: &mut Program,
    member: &mut impl Member,
) -> Result<(u64, u64)> {
    let gone = || Err("the client's program ended by itself".to_owned());
    let began = Instant::now();
    // The interface is up once the keys are in: until then it is dormant.
    let up = format!(
        "cat /sys/class/net/{}/operstate 2>/dev/null || true\n",
        place.interface
    );
    while machine.run(&up)?.trim() != "up" {
        if program.ended()? {
            return gone();
        }
        if member.cancelled() {
            return Err("it was stopped before it had joined".to_owned());
        }
        if began.elapsed() > JOINS {
            return Err(format!("it did not join in {} s", JOINS.as_secs()));
        }
        std::thread::sleep(POLL);
    }
    let (address, prefix, access_point) = match client.address {
        StationAddress::Dhcp => lease(&machine.run(&format!(
            "{} -f -q -n -t 4 -T 3 -i {} -s {}/lease 2>/dev/null || true\n",
            place.dhcp, place.interface, place.directory
        ))?)?,
        StationAddress::Static {
            address,
            prefix,
            access_point,
        } => (address, prefix, access_point),
    };
    drop(machine.run(&place.address_script(address, prefix, access_point))?);
    let first = look(&machine.run(&place.look_script())?)?;
    member.joined(&StationJoined {
        address,
        access_point,
        width: first.width,
        management_protected: first.management_protected,
    })?;
    // It may be gone from the network at its end, and its interface's counts stay.
    while !member.cancelled() {
        if program.ended()? {
            return gone();
        }
        std::thread::sleep(POLL);
    }
    let counts = machine.run(&format!(
        "cat /sys/class/net/{0}/statistics/tx_packets /sys/class/net/{0}/statistics/rx_packets\n",
        place.interface
    ))?;
    let mut counts = counts.lines().map(|line| line.trim().parse::<u64>().ok());
    let mut since = |first: u64| {
        counts
            .next()
            .flatten()
            .and_then(|now| now.checked_sub(first))
            .ok_or_else(|| "the counts of the radio's interface are unreadable".to_owned())
    };
    Ok((since(first.sent)?, since(first.received)?))
}

#[cfg(test)]
mod tests;
