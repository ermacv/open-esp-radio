//! The two checks of a radio of the laboratory's as the client of an access point: the laptop on the router's network,
//! and the router on the laptop's.

use std::{
    io::{Read as _, Write as _},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use oer_host_os_process::Parent;
use oer_lab_client::{
    client::{Client, Event, Running},
    protocol::Operation,
};
use oer_lab_records::{
    claims::{
        Claim,
        spectrum::{Emits, Need, Spectrum},
    },
    laptop::{LaptopOperation, SERVED_ADDRESS},
    readiness::{LAPTOP, ROUTER},
    router::{EchoCount, RouterCoexistence, RouterOperation, RouterSecurity, RsnOverriding},
    station::{
        ACCESS_POINT_OVER_THE_ROUTER, StationAddress, StationJoined, StationLeft, StationPower,
        StationProfile, StationSecurity, StationTells,
    },
};

use crate::{
    Result,
    phone::{
        FormatArg, SENT, SERIES, STATION_NETWORK, SecurityArg, answered, random, said, serves,
    },
};

#[derive(clap::Args)]
pub(crate) struct MembershipArgs {
    /// How the network is joined. One of both is joined by WPA3.
    #[arg(long, value_enum, default_value_t = SecurityArg::Wpa3)]
    security: SecurityArg,
    /// The best of its frames.
    #[arg(long, value_enum, default_value_t = FormatArg::Ht20)]
    format: FormatArg,
    /// The client has an address of its own and does not ask for one.
    #[arg(long)]
    fixed_address: bool,
}

/// What the wired host sends through the router's radio, and hears back.
const LOAD: usize = 8 * 1024 * 1024;
/// How long one step of it may take.
const LOAD_STEP: Duration = Duration::from_secs(10);

/// The laptop's check, in the router's network.
#[derive(clap::Args)]
pub(crate) struct LaptopArgs {
    #[command(flatten)]
    pub(crate) membership: MembershipArgs,
    #[command(flatten)]
    pub(crate) password: PasswordArgs,
}

/// How the password is called in SAE, where it is.
#[derive(clap::Args)]
pub(crate) struct PasswordArgs {
    /// The identifier of the network's password in SAE.
    #[arg(long)]
    password_identifier: Option<String>,
    /// The client names this one, and not the network's.
    #[arg(long, requires = "password_identifier")]
    names_identifier: Option<String>,
}

pub(crate) enum Joins {
    TheLaptop(PasswordArgs),
    TheRouter,
}

/// Begin `operation`: once it is ready, itself and what it said before.
pub(crate) fn begin(client: &mut Client, operation: Operation) -> Result<(Running, Vec<u8>)> {
    let mut running = client.start(operation)?;
    let mut told = Vec::new();
    loop {
        match running.event() {
            Event::Ready => return Ok((running, told)),
            Event::Output(octets) => told.extend(octets),
            Event::Lost(_) => {}
            Event::Finished(Ok(_)) => return Err("it ended before it had begun".into()),
            Event::Finished(Err(why)) => return Err(why.into()),
        }
    }
}

fn end(running: Running) -> Result<serde_json::Value> {
    running.cancel()?;
    Ok(running.finish(&mut std::io::sink())?)
}

fn echoes(client: &mut Client, ping: impl Fn(EchoCount) -> Operation) -> Result<Vec<u32>> {
    let mut all = Vec::new();
    for _ in 0..SERIES {
        oer_host_os_process::check_cancelled()?;
        all.extend(answered(&crate::service::run(
            client,
            ping(EchoCount::Ten),
        )?)?);
    }
    Ok(all)
}

pub(crate) fn check(
    parent: Parent,
    root: &Path,
    owner: String,
    joins: &Joins,
    args: &MembershipArgs,
) -> Result<ExitCode> {
    let channel = crate::phone::channel()?;
    // Before the lease: a build holds nobody up.
    oer_lab_fixture::udhcpc::build(parent, root)?;
    if matches!(joins, Joins::TheRouter) {
        oer_lab_fixture::hostapd::build(parent, root)?;
    }
    let mut client = crate::service::lease(
        owner,
        String::from("stand check of a client"),
        [Claim::exclusive(LAPTOP), Claim::exclusive(ROUTER)]
            .into_iter()
            .chain(Spectrum::wifi(args.format.over(channel)?, Need::Strict, Emits::Normal).claims())
            .collect(),
    )?;
    let (ssid, passphrase) = (format!("oer-client-{}", random(4)?), random(16)?);
    let named = match joins {
        Joins::TheLaptop(password) => password
            .names_identifier
            .as_ref()
            .or(password.password_identifier.as_ref()),
        Joins::TheRouter => None,
    };
    let profile = |address, access_point| StationProfile {
        ssid: ssid.clone(),
        passphrase: passphrase.clone(),
        password_identifier: named.cloned(),
        channel,
        security: match args.security.is() {
            RouterSecurity::Wpa2(_) => StationSecurity::Wpa2,
            RouterSecurity::Wpa2AndWpa3 {
                overriding: RsnOverriding::Alone,
                ..
            } => StationSecurity::Wpa3Overriding,
            RouterSecurity::Wpa3 | RouterSecurity::Wpa2AndWpa3 { .. } => StationSecurity::Wpa3,
        },
        address: if args.fixed_address {
            StationAddress::Static {
                address,
                prefix: 24,
                access_point,
            }
        } else {
            StationAddress::Dhcp
        },
        power: StationPower::Awake,
        tells: StationTells::Events,
    };
    let whole = match joins {
        Joins::TheLaptop(password) => {
            let applied = crate::service::run(
                &mut client,
                Operation::Router {
                    request: RouterOperation::ApplyStationProfile {
                        ssid: ssid.clone(),
                        passphrase: passphrase.clone(),
                        password_identifier: password.password_identifier.clone(),
                        channel,
                        format: args.format.on(channel),
                        security: args.security.is(),
                        coexistence: RouterCoexistence::Ignored,
                        forward_host: None,
                        told: None,
                    },
                },
            )?;
            println!("network: {applied}, the router's");
            let own = Ipv4Addr::new(10, 231, 0, 50);
            let profile = profile(own, STATION_NETWORK);
            the_laptop(&mut client, profile)?
        }
        Joins::TheRouter => {
            let network = args
                .format
                .of_the_laptop(channel, args.security.is(), None)?;
            let served = serves(&mut client, channel, network, &ssid, &passphrase)?;
            let own = Ipv4Addr::new(10, 232, 0, 50);
            let whole = the_router(&mut client, profile(own, SERVED_ADDRESS))?;
            println!("the laptop: {}", end(served)?);
            whole
        }
    };
    let code = if whole {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };
    Ok(crate::service::end_lease(&mut client, code))
}

/// The laptop joins, twenty echoes go each way, and it leaves: whether all were answered.
fn the_laptop(client: &mut Client, profile: StationProfile) -> Result<bool> {
    let (running, joined) = begin(
        client,
        Operation::Laptop {
            request: LaptopOperation::Join { profile },
        },
    )?;
    let joined: StationJoined = serde_json::from_slice(&joined)?;
    println!("joined: {}", serde_json::to_string(&joined)?);
    let there = echoes(client, |count| Operation::Laptop {
        request: LaptopOperation::Ping {
            address: joined.access_point,
            count,
        },
    })?;
    println!("laptop to router: {}", said(&there));
    let back = echoes(client, |count| Operation::Router {
        request: RouterOperation::Ping {
            address: joined.address,
            count,
        },
    })?;
    println!("router to laptop: {}", said(&back));
    println!("left: {}", end(running)?);
    Ok(there.len() == SENT && back.len() == SENT)
}

/// The router joins, twenty echoes go from it, this host's load goes through it both ways, and it leaves: whether all
/// of it arrived by the radio.
fn the_router(client: &mut Client, profile: StationProfile) -> Result<bool> {
    let (running, joined) = begin(
        client,
        Operation::Router {
            request: RouterOperation::Join {
                profile,
                forward_host: Some(this_host()?),
            },
        },
    )?;
    let joined: StationJoined = serde_json::from_slice(&joined)?;
    println!("joined: {}", serde_json::to_string(&joined)?);
    let there = echoes(client, |count| Operation::Router {
        request: RouterOperation::Ping {
            address: joined.access_point,
            count,
        },
    })?;
    println!("router to laptop: {}", said(&there));
    let took = load(joined.access_point)?;
    println!(
        "this host through the router's radio: {LOAD} octets there and back in {} ms",
        took.as_millis()
    );
    let left = end(running)?;
    println!("left: {left}");
    let left: StationLeft = serde_json::from_value(left)?;
    // No packet of the load carries more than a frame of Ethernet: fewer than so many went another way.
    let least = u64::try_from(LOAD / 1_500)?;
    Ok(there.len() == SENT && left.sent >= least && left.received >= least)
}

/// The address from which this host sends to the router's station network.
fn this_host() -> Result<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    // A socket for datagrams sends nothing as it is connected.
    socket.connect((ACCESS_POINT_OVER_THE_ROUTER, 9))?;
    match socket.local_addr()? {
        SocketAddr::V4(own) => Ok(*own.ip()),
        SocketAddr::V6(_) => Err("this host has no IPv4 way to the router".into()),
    }
}

/// Send [`LOAD`] to a listener at `access_point`, this host's own address there, by the router, and hear it back.
fn load(access_point: Ipv4Addr) -> Result<Duration> {
    let listener = TcpListener::bind((access_point, 0))?;
    let port = listener.local_addr()?.port();
    let there = SocketAddr::from((ACCESS_POINT_OVER_THE_ROUTER, port));
    let bounded = |stream: &TcpStream| {
        stream
            .set_read_timeout(Some(LOAD_STEP))
            .and_then(|()| stream.set_write_timeout(Some(LOAD_STEP)))
    };
    let began = Instant::now();
    // The kernel answers for the listener: nobody has to accept yet.
    let mut sender = TcpStream::connect_timeout(&there, LOAD_STEP)?;
    bounded(&sender)?;
    let echo = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        bounded(&stream)?;
        let mut heard = vec![0; LOAD];
        stream.read_exact(&mut heard)?;
        stream.write_all(&heard)
    });
    let sent = (0..LOAD)
        .map(|at| u8::try_from(at % 251).unwrap_or(0))
        .collect::<Vec<_>>();
    sender.write_all(&sent)?;
    let mut heard = vec![0; LOAD];
    sender.read_exact(&mut heard)?;
    echo.join().map_err(|_| "the load's echo panicked")??;
    if heard != sent {
        return Err("the load came back changed".into());
    }
    Ok(began.elapsed())
}
