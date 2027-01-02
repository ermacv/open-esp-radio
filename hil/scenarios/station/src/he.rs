//! The station of an image with HE in networks of HE that differ in what they demand of a station, and in one of HT.

use std::time::Duration;

use oer_hil_host_air::{Request as Asked, Response};
use oer_hil_host_echo::link::own_chains;
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Main, Scenario, check};
use oer_hil_services_station::{HeDemand, Security};
use oer_lab_records::router::{
    HeBasicSet, RouterChannelWidth, RouterFormat, RouterSecurity, RouterStation,
};
use oer_lab_records::station_link::RateFormat;
use oer_protocols_ieee802_wire::Eui48;
use serde_json::json;

use crate::KEYS;
use crate::a_set;
use crate::many;
use crate::measured::{FLOOD, Joined, Went, Wide, one_after_the_other};
use crate::network::{Listens, NEEDS, Network};
use crate::pings;
use crate::station::{joins, leases, names, stands};
use crate::{LINK, leaves, traffic};

const CASES: [Case; 5] = [
    Case {
        name: "he-basic-0-7",
        within: Duration::from_secs(240),
        run: basic_to_7,
    },
    Case {
        name: "he-basic-0-9",
        within: Duration::from_secs(240),
        run: basic_to_9,
    },
    Case {
        name: "he-basic-0-11",
        within: Duration::from_secs(240),
        run: basic_to_11,
    },
    Case {
        name: "he-basic-eight-streams",
        within: Duration::from_secs(240),
        run: basic_eight_streams,
    },
    Case {
        name: "ht",
        within: Duration::from_secs(240),
        run: ht,
    },
];

pub fn main() -> Main {
    let scenario = Scenario::new("station-he", "hil-station-he", &KEYS).using_air_exclusively();
    oer_hil_host_harness::main(
        &scenario,
        &[
            Group::built(&[("dut", &["speed"])], &CASES).leasing(&NEEDS),
            Group::built(&[("dut", &["speed"])], &a_set::CASES).leasing(&NEEDS),
            Group::built(&[("dut", &[])], &many::OF_HE).leasing(&NEEDS),
        ],
    )
}

/// A request with HE of a station of one stream, HE-MCS 0 to 9, on channel 13 in Germany. The rule's 20 dBm less the
/// 2.33 dBi of the module's antenna leave 17 whole dBm, and the PHY's targets are 20, 20, 20, 20, 19, 19, 18, 18, 16
/// and 15 dBm from HE-MCS 0 on: the first eight are 17. The least is -11 dBm. In octets as the elements have them, the
/// second each HE-MCS's distance below the first (IEEE Std 802.11-2024, 9.4.2.13, 9.4.2.247.4, 9.4.2.263).
const WITH_HE: Asked = Asked {
    he_mcs: Some([0xfd, 0xff, 0xfd, 0xff]),
    he_stbc: Some(false),
    power: Some([0xf5, 0x11]),
    ul_mu_power: Some([0, 0, 0, 0, 0, 0, 0, 1, 2, 0, 0]),
};
/// One without.
const WITHOUT_HE: Asked = Asked {
    he_mcs: None,
    he_stbc: None,
    power: None,
    ul_mu_power: None,
};

fn basic_to_7(cx: &mut Cx<'_>) -> Result<(), Failure> {
    joined_by(
        cx,
        demanding(HeBasicSet::To7),
        Some(0xfffc),
        (RateFormat::He, HeDemand::Met),
    )
}

fn basic_to_9(cx: &mut Cx<'_>) -> Result<(), Failure> {
    joined_by(
        cx,
        demanding(HeBasicSet::To9),
        Some(0xfffd),
        (RateFormat::He, HeDemand::Met),
    )
}

/// The network demands HE-MCS 10 and 11, which the station has not.
fn basic_to_11(cx: &mut Cx<'_>) -> Result<(), Failure> {
    joined_by(
        cx,
        demanding(HeBasicSet::To11),
        Some(0xfffe),
        (RateFormat::Ht, HeDemand::Met),
    )
}

/// The network demands eight streams, which neither the station nor its access point has: the image's policy disregards
/// it (IEEE Std 802.11-2024, 26.17.1), and says so of the link.
fn basic_eight_streams(cx: &mut Cx<'_>) -> Result<(), Failure> {
    joined_by(
        cx,
        demanding(HeBasicSet::EightStreams),
        Some(0),
        (RateFormat::He, HeDemand::Disregarded),
    )
}

fn ht(cx: &mut Cx<'_>) -> Result<(), Failure> {
    joined_by(
        cx,
        RouterFormat::Ht(RouterChannelWidth::Mhz20),
        None,
        (RateFormat::Ht, HeDemand::Met),
    )
}

pub const fn demanding(basic: HeBasicSet) -> RouterFormat {
    RouterFormat::He {
        width: RouterChannelWidth::Mhz20,
        basic,
    }
}

/// Of a thousand datagrams, how many may be missing at the device: this host offers more than the link carries, so
/// what waits at the router is lost there. Of the device's, which the router acknowledges, ten.
const MISSING_OF_ITS_OWN: u64 = 10;
const PERMILLE: u64 = 1_000;
/// How long the router's program may take to know of a station that is linked.
const KNOWS: Duration = Duration::from_millis(500);

/// The station joins a network of `format` with `by`, and carries traffic there. `demands` is what the network has to say
/// of its basic HE set, and `demand` what the station has to say of the link.
fn joined_by(
    cx: &mut Cx<'_>,
    format: RouterFormat,
    demands: Option<u16>,
    (by, demand): (RateFormat, HeDemand),
) -> Result<(), Failure> {
    let network = Network::of(cx, RouterSecurity::Wpa3, format)?;
    names(cx, &network, Security::Wpa3, network.passphrase())?;
    let listens = Listens::begins(cx)?;
    let linked = joins(cx, LINK)?;
    let own = Eui48::new(stands(cx)?.own);
    std::thread::sleep(KNOWS);
    let known = Network::station(cx, own)?;
    let heard = listens.ends(own)?;
    cx.measure(
        "joined",
        json!({ "linked": format!("{linked:?}"), "heard": heard, "the_router_knows": known }),
    );
    // The lease is the first that goes sealed. Where it does not come, what became of the frames says why: the router
    // acknowledges a frame before it opens it.
    let leased = leases(cx, LINK);
    let stood = Network::link(cx, "behind-the-lease", own)?;
    let chains = own_chains(cx)?;
    cx.measure(
        "behind-the-lease",
        json!({ "the_router": stood, "its_chains": chains }),
    );
    check(
        linked.demand == demand,
        format!("the station says of the demand: {:?}", linked.demand),
    )?;
    let he = by == RateFormat::He;
    asked(heard.request, if he { WITH_HE } else { WITHOUT_HE })?;
    answered(heard.response, demands)?;
    let expected = RouterStation {
        present: true,
        authenticated: true,
        associated: true,
        authorized: true,
        ht: true,
        he,
    };
    check(
        known == expected,
        format!("the router knows the station so: {known:?}"),
    )?;
    let address = leased?;

    let joined = Joined::at(cx, "", address, 20)?;
    pings::answers(cx, "pings", joined.address)?;
    let echoed = traffic::datagrams(joined.address)?;
    cx.measure("datagrams", json!(echoed));
    check(echoed >= 9, format!("{echoed} of 10 datagrams came back"))?;
    let before = stands(cx)?;
    let [sent, received] =
        one_after_the_other(cx, &joined, if he { FLOOD } else { Wide::Mhz20.offered() })?;
    let now = stands(cx)?;
    leaves(cx)?;
    check(
        now.interrupted == before.interrupted,
        format!("the link fell: {now:?}"),
    )?;
    for (whose, went) in [("the station's", &sent), ("the router's", &received)] {
        check(
            went.datagrams > 0,
            format!("none of {whose} datagrams went"),
        )?;
        by_its_format(whose, went, by)?;
    }
    check(
        sent.missing.saturating_mul(PERMILLE) <= sent.datagrams.saturating_mul(MISSING_OF_ITS_OWN),
        format!(
            "{} of the station's {} datagrams did not come",
            sent.missing, sent.datagrams
        ),
    )
}

/// The highest rate of HT at 20 MHz with one stream (IEEE Std 802.11-2024, Table 19-27), in megabits a second. Texts that
/// come faster came by HE.
const MOST_OF_HT20: f64 = 72.2;

/// The datagrams of `whose` went by the format `by`. The router's radio tells the rate of the last frame, whatever it was:
/// behind the data one of an older format may come, which says nothing of them.
fn by_its_format(whose: &str, went: &Went, by: RateFormat) -> Result<(), Failure> {
    let rate = went.rate.as_ref();
    let text = rate.map_or("no rate", |rate| rate.text.as_str());
    match rate.map(|rate| (rate.format, rate.width_mhz)) {
        Some((format, 20)) if format == by => Ok(()),
        Some((RateFormat::Legacy, _)) | None
            if by == RateFormat::He && went.mbit_per_s > MOST_OF_HT20 =>
        {
            Ok(())
        }
        Some((RateFormat::Legacy, _)) | None => Err(Failure::NotJudged(
            Cause::Evidence,
            format!(
                "{whose} last frame went at {text}, and {} Mbit/s say no format",
                went.mbit_per_s
            ),
        )),
        Some(_) => Err(Failure::Fail(format!("{whose} last frame went at {text}"))),
    }
}

/// The request says `expected` of HE and of its powers. One that was not heard refutes nothing.
fn asked(heard: Option<Asked>, expected: Asked) -> Result<(), Failure> {
    let heard = heard.ok_or_else(|| missed("the request"))?;
    check(heard == expected, format!("the request says {heard:02x?}"))
}

/// The response grants the join, and the network is the case's.
fn answered(heard: Option<Response>, demands: Option<u16>) -> Result<(), Failure> {
    let heard = heard.ok_or_else(|| missed("the response"))?;
    let expected = Response {
        status: 0,
        basic_he: demands,
    };
    check(heard == expected, format!("the response says {heard:04x?}"))
}

fn missed(what: &str) -> Failure {
    Failure::NotJudged(Cause::Evidence, format!("the ear missed {what}"))
}

#[cfg(test)]
mod tests {
    use oer_lab_records::station_link::Bitrate;

    use super::*;

    /// A frame of an older format behind the data neither proves HE nor refutes it, and speed proves it alone.
    #[test]
    fn the_format_of_the_data_is_proven_by_its_last_frame_or_by_its_speed() {
        use RateFormat::{He, Ht, Legacy};
        let of = |format, mbit_per_s, by| {
            let went = Went {
                datagrams: 1,
                missing: 0,
                mbit_per_s,
                rate: Some(Bitrate {
                    text: String::new(),
                    kbit_per_s: None,
                    format,
                    mcs: None,
                    streams: None,
                    width_mhz: 20,
                    short_gi: false,
                }),
            };
            by_its_format("its", &went, by)
        };
        assert!(of(He, 1.0, He).is_ok() && of(Ht, 1.0, Ht).is_ok());
        assert!(of(Legacy, 87.4, He).is_ok());
        for (format, speed, by) in [(Ht, 87.4, He), (He, 60.0, Ht)] {
            assert!(matches!(of(format, speed, by), Err(Failure::Fail(_))));
        }
        for (speed, by) in [(72.2, He), (60.0, Ht)] {
            assert!(matches!(
                of(Legacy, speed, by),
                Err(Failure::NotJudged(Cause::Evidence, _))
            ));
        }
    }
}
