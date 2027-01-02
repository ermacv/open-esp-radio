//! What the vendor's station carries over the rows of the gate ([`crate::gate`]), by a program of the laboratory
//! (`lab/peers/esp32s31-wifi-speed`): told, for the gate asks nine tenths of it.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::Duration;

use oer_hil_host_echo::link::{LASTS, OCTETS, counted, io, mbit, opens, paced, spread};
use oer_hil_host_echo::traffic::{self, ECHO, Flowed};
use oer_hil_host_harness::{Case, Cx, Failure, Group, Guest, Main, Scenario, check};
use oer_lab_records::router::{HeBasicSet, RouterChannelWidth, RouterFormat, RouterSecurity};
use serde_json::{Value, json};

use crate::KEYS;
use crate::he::demanding;
use crate::measured::{FLOOD, Joined, NEARLY_FULL, Wide};
use crate::network::{MOVING_NEEDS, Network};
use crate::station::DUT;
use crate::turns::{ANSWERS, JOINS, POWER, comes_as_wide, fields, lacks, one};

/// The protocol that the program speaks, and where it listens.
const PROTOCOL: u32 = 1;
const PORT: u16 = 5_001;
/// What a measurement may take beside its ten seconds.
const BEHIND: Duration = Duration::from_secs(20);

const CASES: [Case; 3] = [
    Case {
        name: "at-40-mhz",
        within: Duration::from_secs(480),
        run: at_40,
    },
    Case {
        name: "by-he",
        within: Duration::from_secs(360),
        run: by_he,
    },
    Case {
        name: "joins",
        within: Duration::from_secs(240),
        run: joined,
    },
];

/// The program of scenario `name`, which has `guest` on the board of `image` in each case.
pub fn main(name: &'static str, image: &'static str, guest: &'static str) -> Main {
    let scenario = Scenario::new(name, image, &KEYS)
        .using_air_exclusively()
        .visited_by(guest);
    oer_hil_host_harness::main(
        &scenario,
        &[Group::built(&[("dut", &["speed"])], &CASES).leasing(&MOVING_NEEDS)],
    )
}

fn at_40(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let wide = RouterFormat::Ht(RouterChannelWidth::Mhz40Below);
    let network = Network::of(cx, RouterSecurity::Wpa3, wide)?;
    let mut station = Station::comes(cx, &network, ("ht40", 40))?;
    let offered = Wide::Mhz40.offered();
    station.echoes()?;
    station.received(offered, "received")?;
    station.sent("sent")?;
    station.stream_received()?;
    station.stream_sent()?;
    station.beside("beside-received", |station| {
        station.received(offered, "received-beside-echoes")
    })?;
    station.beside("beside-sent", |station| station.sent("sent-beside-echoes"))?;
    station.beside("beside-both-ways-65", Station::both_ways_65)?;
    station.guest.ends()
}

fn by_he(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, demanding(HeBasicSet::To7))?;
    let mut station = Station::comes(cx, &network, ("he20", 20))?;
    station.echoes()?;
    station.received(FLOOD, "received")?;
    station.sent("sent")?;
    station.guest.ends()
}

/// From the vendor's connect to an address, with every channel looked at: the report has the time.
fn joined(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let wide = RouterFormat::Ht(RouterChannelWidth::Mhz40Below);
    let network = Network::of(cx, RouterSecurity::Wpa3, wide)?;
    let mut guest = cx.guest(DUT, PROTOCOL)?;
    let (name, passphrase) = (network.name(), network.passphrase());
    let told = guest.ask(&format!("JOIN 0 ht40 {POWER} {name} {passphrase}"), JOINS)?;
    let report = fields(one(&told, "JOINED")?);
    guest.case().measure("joined", report);
    guest.ends()
}

/// The vendor's station, linked.
struct Station<'c, 'a> {
    guest: Guest<'c, 'a>,
    joined: Joined,
}

impl<'c, 'a> Station<'c, 'a> {
    fn comes(cx: &'c mut Cx<'a>, network: &Network, format: (&str, u32)) -> Result<Self, Failure> {
        let mut guest = cx.guest(DUT, PROTOCOL)?;
        let joined = comes_as_wide(&mut guest, "", network, format)?;
        Ok(Self { guest, joined })
    }

    /// A hundred lone echoes, 20 ms apart.
    fn echoes(&mut self) -> Result<(), Failure> {
        let first = traffic::datagrams(self.joined.address)?;
        let came = traffic::quick(self.joined.address)?;
        let told = json!({ "first": first, "then": spread(&came) });
        self.guest.case().measure("echoes", told);
        Ok(())
    }

    /// A hundred beside `row`.
    fn beside(
        &mut self,
        name: &str,
        row: impl FnOnce(&mut Self) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let echoes = traffic::Echoes::begin(self.joined.address)?;
        row(self)?;
        let came = echoes.ended()?;
        self.guest
            .case()
            .measure(format!("echoes-{name}"), spread(&came));
        Ok(())
    }

    fn received(&mut self, offered: u64, row: &str) -> Result<(), Failure> {
        let ms = LASTS.as_millis();
        self.guest.ask(&format!("GO udp-in {ms}"), ANSWERS)?;
        let socket = socket_at(self.joined.address, PORT)?;
        let whole = LASTS.saturating_add(Duration::from_millis(500));
        let (_, unsent) = paced(&socket, (offered, OCTETS), whole);
        let moved = self.ended()?;
        let told = json!({ "offered_mbit_per_s": offered / 1_000_000, "unsent": unsent });
        self.tells(row, &moved, told)
    }

    /// An end of this host's for what the program sends, whose way back an echo opened, and where it is reached.
    fn opened(&self) -> Result<(UdpSocket, SocketAddrV4), Failure> {
        let socket = socket_at(self.joined.address, ECHO)?;
        let own = opens(&socket)?;
        socket
            .connect(SocketAddrV4::new(self.joined.address, PORT))
            .map_err(io("a socket"))?;
        Ok((socket, own))
    }

    /// 65 Mbit/s offered each way at once, as the gate does ([`NEARLY_FULL`]).
    fn both_ways_65(&mut self) -> Result<(), Failure> {
        let (offered, pace) = NEARLY_FULL;
        let (socket, own) = self.opened()?;
        let (ms, address, port) = (LASTS.as_millis(), own.ip(), own.port());
        let pace = pace.unwrap_or(0);
        self.guest.ask(
            &format!("GO udp-both {ms} {address} {port} {pace}"),
            ANSWERS,
        )?;
        let (sent, (came, octets, us)) = std::thread::scope(|scope| {
            let sends = scope.spawn(|| paced(&socket, (offered, OCTETS), LASTS));
            let came = counted(&socket);
            (sends.join(), came)
        });
        let (went, unsent) =
            sent.map_err(|_| Failure::Defect("this host's datagrams ended".to_owned()))?;
        let moved = self.ended()?;
        let told = json!({
            "went": went,
            "unsent": unsent,
            "came": came,
            "mbit_per_s_by_the_host": mbit(octets, us),
            "mbit_per_s_to_it": mbit(moved.came_octets, moved.us.into()),
        });
        self.tells("both-ways-65", &moved, told)
    }

    fn sent(&mut self, row: &str) -> Result<(), Failure> {
        let (socket, own) = self.opened()?;
        let (ms, address, port) = (LASTS.as_millis(), own.ip(), own.port());
        self.guest
            .ask(&format!("GO udp-out {ms} {address} {port}"), ANSWERS)?;
        let (came, octets, us) = counted(&socket);
        let moved = self.ended()?;
        let told = json!({ "came": came, "mbit_per_s_by_the_host": mbit(octets, us) });
        self.tells(row, &moved, told)
    }

    fn stream_received(&mut self) -> Result<(), Failure> {
        self.stream("stream-received", "tcp-in", |at| {
            traffic::write_stream(at, LASTS)
        })
    }

    fn stream_sent(&mut self) -> Result<(), Failure> {
        self.stream("stream-sent", "tcp-out", traffic::read_stream)
    }

    fn stream(
        &mut self,
        row: &str,
        way: &str,
        host: impl FnOnce((Ipv4Addr, u16)) -> Result<Flowed, Failure>,
    ) -> Result<(), Failure> {
        let ms = LASTS.as_millis();
        self.guest.ask(&format!("GO {way} {ms}"), ANSWERS)?;
        // Its task listens before who connects to it.
        std::thread::sleep(Duration::from_millis(500));
        let went = host((self.joined.address, PORT))?;
        let moved = self.ended()?;
        let told = json!({
            "octets_of_the_host": went.octets,
            "mbit_per_s_by_the_host": mbit(went.octets, went.whole.as_micros()),
        });
        self.tells(row, &moved, told)
    }

    /// What the program told of the measurement that runs, with its link still up.
    fn ended(&mut self) -> Result<Moved, Failure> {
        let reports = self.guest.ask("REPORT", LASTS.saturating_add(BEHIND))?;
        let link = one(&reports, "LINK")?;
        check(
            link.field("state") == Some("up") && link.field("disconnects") == Some("0"),
            format!("the vendor's link: {:?}", link.fields),
        )?;
        let moved = one(&reports, "MOVED")?;
        let count = |key: &str| moved.parsed::<u64>(key).ok_or_else(|| lacks("MOVED"));
        Ok(Moved {
            octets: count("octets")?,
            came_octets: count("came_octets")?,
            us: count("us")?,
            idle_us: [count("idle0_us")?, count("idle1_us")?],
            told: fields(moved),
        })
    }

    fn tells(&mut self, row: &str, moved: &Moved, beside: Value) -> Result<(), Failure> {
        let told = json!({
            "mbit_per_s": mbit(moved.octets, moved.us.into()),
            "harts_busy_permille": moved.idle_us.map(|idle| busy(moved.us, idle)),
            "program": moved.told,
            "host": beside,
        });
        let case = self.guest.case();
        case.measure(row, told);
        self.joined.ends(case, row)
    }
}

/// A measurement of the program's.
struct Moved {
    octets: u64,
    /// Of a measurement both ways, those that came to it.
    came_octets: u64,
    us: u64,
    idle_us: [u64; 2],
    told: Value,
}

/// The permille of `us` that were not idle; none of no time.
fn busy(us: u64, idle: u64) -> Option<u64> {
    us.saturating_sub(idle)
        .saturating_mul(1_000)
        .checked_div(us)
}

fn socket_at(address: Ipv4Addr, port: u16) -> Result<UdpSocket, Failure> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(io("a socket"))?;
    socket
        .connect(SocketAddrV4::new(address, port))
        .map_err(io("a socket"))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hart_was_busy_for_what_it_was_not_idle() {
        assert_eq!(busy(10_000, 2_500), Some(750));
        // The two clocks are read one behind the other.
        assert_eq!(busy(10_000, 10_001), Some(0));
        assert_eq!(busy(0, 0), None);
    }
}
