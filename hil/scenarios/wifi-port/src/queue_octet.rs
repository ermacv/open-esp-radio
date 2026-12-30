//! What a station may write into the second octet of its QoS Control field, sealed: whether the access point's MAC leaves
//! it out of the additional authenticated data as it opens the frame (IEEE Std 802.11-2024, 12.5.2.3.3). The sender's MAC
//! leaves it out as it seals: the stand's router opened such frames.

use std::collections::BTreeMap;
use std::time::Duration;

use oer_hil_host_air::{Fcs, Records, Refusal, radiotap};
use oer_hil_host_harness::{Case, Cause, Cx, Failure, Group, Need};
use oer_hil_services_wifi_port::{
    Agree, Agreed, Category, Join, Key, Long, Protection, RateSet, Reserves, SetRate, Traffic,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::{
    channel::{ChannelWidth, Ghz2_4Channel},
    frame::{DecodedHeader, QosControl, QueueSaid},
};

use crate::{
    AP, FRAMES, HT_MCS7, STATIONS, STEP, aggregated, boot, check, ear, join, keep, one_way, start,
    start_bss,
};

/// The boards' channel, by their image.
const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(crate::HOME, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("the boards' channel is one of 2.4 GHz"),
};

/// The one case. It leases the router, whose radio listens for the boards alone.
pub(crate) const CASES: Group = Group::built(
    &[(AP, &["access-point"])],
    &[Case {
        name: "the-queues-octet",
        within: Duration::from_secs(240),
        run: the_queues_octet,
    }],
)
.leasing(&NEEDS);

/// What the case leases.
const NEEDS: [Need; 2] = ear::needs(CHANNEL);

/// The frames with the octet at the least that the ear has to hear.
const HEARD: u64 = 20;

/// Sealed frames of the station, alone and in aggregates: with zeroes in the octet, so that the boards are known to work,
/// and then with the word that the size of its queue is unknown.
fn the_queues_octet(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for (traffic, queue, name) in [
        (Traffic::Qos, QueueSaid::NoTxopAsked, "zeroes"),
        (Traffic::QosOfUnknownQueue, QueueSaid::Unknown, "unknown"),
    ] {
        let listening = ear::listens(cx, &format!("{name}.pcap"), CHANNEL)?;
        let sent = goes(cx, traffic, name);
        let (file, _) = ear::heard(listening)?;
        // What the boards said comes first: the ear tells only whether it was asked rightly.
        let station = sent?;
        let said = fields(&file, station).map_err(|error| {
            Failure::NotJudged(Cause::Evidence, format!("the capture: {error}"))
        })?;
        keep(cx, "router", &format!("{name}/heard"), &said);
        let wanted = word(QosControl::from_bytes([0; 2]).saying(queue));
        let heard = said.get(&wanted).copied().unwrap_or(0);
        if heard < HEARD || said.len() != 1 {
            return Err(Failure::NotJudged(
                Cause::Evidence,
                format!("{name}: the ear heard the fields {said:?}, and {wanted} was asked"),
            ));
        }
    }
    Ok(())
}

/// The station joins with `traffic` and sends; its address.
fn goes(cx: &mut Cx<'_>, traffic: Traffic, name: &str) -> Result<Eui48, Failure> {
    let [station, _] = STATIONS;
    boot(cx)?;
    let ap = start(cx, AP)?.access_point;
    let own = start(cx, station)?.station;
    start_bss(cx, AP, Protection::Sealed(Key::Third))?;
    for (role, peer) in [(AP, own), (station, ap)] {
        let link = Join {
            at: 0,
            peer,
            protection: Protection::Sealed(Key::First),
            traffic,
            reserves: Reserves::Nothing,
        };
        join(cx, role, link)?;
    }
    one_way(cx, ((station, 0), (AP, 0)), 0, &format!("{name}/alone"))?;
    let agreed = cx.device(station)?.call(
        Agree {
            at: 0,
            category: Category::BestEffort,
        },
        STEP,
    )?;
    check(
        matches!(agreed, Agreed::Agreed { window } if window > 1),
        format!("{name}: {agreed:?}"),
    )?;
    let set = cx.device(station)?.call(SetRate { rate: HT_MCS7 }, STEP)?;
    check(set == RateSet::Set, format!("{name}: {set:?}"))?;
    aggregated(
        cx,
        (station, AP),
        (FRAMES, Long::Short, Category::BestEffort),
        &format!("{name}/aggregates"),
    )?;
    Ok(Eui48::new(own))
}

/// The field in its order on the air, as `0x10ff`.
fn word(field: QosControl) -> String {
    let [first, second] = field.to_bytes();
    format!("0x{first:02x}{second:02x}")
}

/// The QoS Control fields of the data frames of `station` in a capture, and how many had each.
fn fields(octets: &[u8], station: Eui48) -> Result<BTreeMap<String, u64>, Refusal> {
    let mut said: BTreeMap<String, u64> = BTreeMap::new();
    for record in Records::new(octets)? {
        let record = record?;
        let field = radiotap::read(record.octets)
            .filter(|received| received.fcs != Fcs::Failed)
            .and_then(|received| DecodedHeader::decode(received.frame))
            .filter(|header| header.transmitter() == station)
            .and_then(|header| header.qos());
        if let Some(field) = field {
            let count = said.entry(word(field)).or_default();
            *count = count.saturating_add(1);
        }
    }
    Ok(said)
}
