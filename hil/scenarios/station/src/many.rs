//! Fifty runs of the radio in one boot, each as the first: a start, a joining, a lease, data each way, an end.

use std::time::{Duration, Instant};

use oer_hil_host_echo::link::{
    BEHIND, Goes, OCTETS, counted, first_echo, mbit, moved, moves, opens, own_stops, paced,
    socket_to, way_to,
};
use oer_hil_host_harness::{Case, Cx, Failure, check};
use oer_hil_services_link::{MoveDatagrams, OwnStops, Way};
use oer_hil_services_station::{Linked, Security};
use oer_lab_records::router::{HeBasicSet, RouterChannelWidth, RouterFormat, RouterSecurity};
use serde_json::json;

use crate::network::Network;
use crate::station::{DUT, joins, leases, names, stands};
use crate::{LINK, ends};

const WITHIN: Duration = Duration::from_secs(1_200);
pub const OF_HT: [Case; 1] = [Case {
    name: "fifty-runs",
    within: WITHIN,
    run: |cx| fifty(cx, RouterFormat::Ht(RouterChannelWidth::Mhz40Below)),
}];
pub const OF_HE: [Case; 1] = [Case {
    name: "fifty-runs",
    within: WITHIN,
    run: |cx| {
        fifty(
            cx,
            RouterFormat::He {
                width: RouterChannelWidth::Mhz20,
                basic: HeBasicSet::To9,
            },
        )
    },
}];

const RUNS: usize = 50;
/// The first runs and the last, which are compared.
const TEN: usize = 10;
/// How long data goes each way in a run, in milliseconds.
const TWO_SECONDS: u32 = 2_000;
/// More than the image takes at either format: it says how fast that is.
const OFFERED: u64 = 120_000_000;

struct Run {
    linked: Linked,
    /// From the Connect, which starts the radio, to the link.
    to_the_link: Duration,
    /// From the address to the first echo.
    to_the_echo: Duration,
    from_it: f64,
    to_it: f64,
}

fn fifty(cx: &mut Cx<'_>, format: RouterFormat) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, format)?;
    let before = stands(cx)?;
    let mut runs = Vec::new();
    for number in 0..RUNS {
        let run = one(cx, &network)?;
        cx.measure(
            "run",
            json!({
                "number": number,
                "to_the_link_ms": run.to_the_link.as_millis(),
                "to_the_echo_ms": run.to_the_echo.as_millis(),
                "mbit_per_s_from_it": run.from_it,
                "mbit_per_s_to_it": run.to_it,
            }),
        );
        runs.push(run);
    }
    let behind = stands(cx)?;
    let own = own_stops(cx)?;
    cx.measure(
        "behind-the-runs",
        json!({
            "failures": behind.failures.wrapping_sub(before.failures),
            "interrupted": behind.interrupted.wrapping_sub(before.interrupted),
            "random": behind.random_failures.wrapping_sub(before.random_failures),
            "own_stops": format!("{own:?}"),
        }),
    );
    check(own == OwnStops::default(), format!("{own:?}"))?;
    check(
        behind.interrupted == before.interrupted,
        "a link fell by itself",
    )?;
    if let Some(first) = runs.first()
        && let Some(other) = runs.iter().find(|run| run.linked != first.linked)
    {
        return Err(Failure::Fail(format!(
            "{:?} behind {:?}",
            other.linked, first.linked
        )));
    }
    let (first, last) = (
        runs.get(..TEN).unwrap_or_default(),
        runs.get(RUNS.saturating_sub(TEN)..).unwrap_or_default(),
    );
    let compared = [
        (
            "mbit-from-it",
            (|run| run.from_it) as fn(&Run) -> f64,
            0.9,
            1.1,
        ),
        ("mbit-to-it", |run| run.to_it, 0.9, 1.1),
        (
            "ms-to-the-link",
            |run| run.to_the_link.as_secs_f64() * 1_000.0,
            0.8,
            1.2,
        ),
    ]
    .map(|(name, of, least, most)| {
        let (first, last) = (median(first, of), median(last, of));
        cx.measure(
            format!("median-{name}"),
            json!({ "of_the_first_ten": first, "of_the_last_ten": last }),
        );
        (
            last >= first * least && last <= first * most,
            format!("{name}: {first} in the first ten runs, {last} in the last"),
        )
    });
    for (alike, said) in compared {
        check(alike, said)?;
    }
    Ok(())
}

fn median(runs: &[Run], of: fn(&Run) -> f64) -> f64 {
    let mut each: Vec<f64> = runs.iter().map(of).collect();
    each.sort_by(f64::total_cmp);
    each.get(each.len() / 2).copied().unwrap_or(0.0)
}

fn one(cx: &mut Cx<'_>, network: &Network) -> Result<Run, Failure> {
    // The radio's end forgot the network too.
    names(cx, network, Security::Wpa3, network.passphrase())?;
    let begun = Instant::now();
    let linked = joins(cx, LINK)?;
    let to_the_link = begun.elapsed();
    let address = leases(cx, LINK)?;
    let to_the_echo = first_echo(address, LINK)?;
    let socket = socket_to(address)?;
    let own = opens(&socket)?;
    let posted = cx.device(DUT)?.post(MoveDatagrams {
        ms: TWO_SECONDS,
        ..way_to(own, Goes::One)
    })?;
    let (_, octets, us) = counted(&socket);
    moved(cx.device(DUT)?.wait(posted, BEHIND)?)?;
    let posted = cx.device(DUT)?.post(MoveDatagrams {
        ms: TWO_SECONDS,
        ..moves(Way::FromTheHost)
    })?;
    paced(&socket, (OFFERED, OCTETS), Duration::from_millis(2_500));
    let taken = moved(cx.device(DUT)?.wait(posted, BEHIND)?)?;
    ends(cx)?;
    Ok(Run {
        linked,
        to_the_link,
        to_the_echo,
        from_it: mbit(octets, us).unwrap_or(0.0),
        to_it: mbit(taken.octets.into(), taken.us.into()).unwrap_or(0.0),
    })
}
