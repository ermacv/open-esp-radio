//! MEASURE: R9 and R10 of `tasks/750`. The host builds each frame octet for octet, the sender
//! sends it, the receiver gives back what lay in its buffer with the receive header's tail, and
//! the host opens it. R11 asks the same of a station that joined, of an access point, and of frames
//! to a group.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    self as service, Bit, Capture, Captured, CapturedIs, FrameCipher, FrameSent, KeyAt, PairKey,
    SendFrame, Stand, StandIs, TsfIs, TsfRead,
};
use oer_portable_crypto_contracts_engine::block::Aes128Engine as _;
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_portable_values_bounded::bits::U64;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_cipher::bip::protect;
use oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation;
use oer_protocols_ieee80211_wire::bip::{IgtkKeyId, MANAGEMENT_MIC_ELEMENT_LEN};
use oer_protocols_ieee80211_wire::security::Spp;

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver, target};
use crate::{RECEIVER, SENDER, STEP, keep};

const KEY: [u8; 16] = *b"oer-probe-cell-e";
const OTHER: [u8; 16] = *b"another-key-here";
/// How often each frame goes, a packet number and a Sequence Number each.
const TIMES: u8 = 4;
const WINDOW_MS: u32 = 600;
/// SA Query Request (IEEE Std 802.11-2020, 9.6.9.2): category 8, action 0, a transaction.
const SA_QUERY: [u8; 4] = [8, 0, 0x5a, 0xa5];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Seal {
    Open,
    /// Sealed here under the pair's key.
    Right,
    DamagedMic,
    OtherKey,
    /// Laid open behind its CCMP header, for the sender's MAC to seal.
    ByTheMac,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Action,
    Data,
    /// A Deauthentication of reason 7.
    Deauthentication,
}

impl Kind {
    /// The body of a management frame, by which its opening is told.
    fn body(self) -> &'static [u8] {
        match self {
            Self::Action => &SA_QUERY,
            Self::Deauthentication => &[7, 0],
            Self::Data => &[0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0xb5],
        }
    }
}

/// Who a frame is for, whose and of which network.
#[derive(Clone, Copy, Debug)]
struct Way {
    receiver: [u8; 6],
    sender: [u8; 6],
    bssid: [u8; 6],
    /// Of the CCMP header.
    key_id: u8,
}

/// The MPDU of `kind`, without its FCS.
fn frame(kind: Kind, seal: Seal, way: Way, sequence: u16, number: u8) -> Vec<u8> {
    let mut frame = match kind {
        Kind::Action => vec![0xd0, 0x00, 0, 0],
        Kind::Data => vec![0x08, 0x00, 0, 0],
        Kind::Deauthentication => vec![0xc0, 0x00, 0, 0],
    };
    if seal != Seal::Open {
        frame[1] |= 0x40;
    }
    frame.extend(way.receiver);
    frame.extend(way.sender);
    frame.extend(way.bssid);
    frame.extend((sequence << 4).to_le_bytes());
    if seal != Seal::Open {
        frame.extend([number, 0, 0, 0x20 | way.key_id << 6, 0, 0, 0, 0]);
    }
    frame.extend(kind.body());
    if kind == Kind::Data {
        frame.extend((0..32).map(|octet: u8| octet ^ 0x33));
    }
    let key = match seal {
        Seal::Open | Seal::ByTheMac => return frame,
        Seal::Right | Seal::DamagedMic => KEY,
        Seal::OtherKey => OTHER,
    };
    frame.extend([0; 8]);
    CcmpAssociation::new(Spp::NotNegotiated)
        .seal(&mut SoftwareAes128, &Ccmp128Key::new(&key), &mut frame)
        .expect("the host seals its own frame");
    if seal == Seal::DamagedMic
        && let Some(last) = frame.last_mut()
    {
        *last ^= 1;
    }
    frame
}

/// What a capture is of `sent`, the frame as it went (or was laid).
fn what(capture: &Capture, sent: &[u8], kind: Kind, seal: Seal) -> String {
    let got = &capture.octets[..];
    let body = 24 + 8;
    let clear = match sent.get(1).is_some_and(|control| control & 0x40 != 0) {
        true => kind.body(),
        false => &[],
    };
    // The MAC writes Duration, Sequence Control and Retry itself.
    let same = |from: usize, to: usize| got.get(from..to) == sent.get(from..to);
    let whole = same(24, sent.len());
    if !clear.is_empty() && got.get(body..body + clear.len()) == Some(clear) {
        return "opened: its body lies clear behind the CCMP header".into();
    }
    if whole && seal != Seal::ByTheMac {
        return "as sent".into();
    }
    // Sealed by the MAC, or not what went: the host opens it, by either nonce.
    for length in [24 + 8 + kind.body().len() + 8, sent.len()] {
        let mut frame = got.get(..length).unwrap_or(&[]).to_vec();
        if CcmpAssociation::new(Spp::NotNegotiated)
            .open(&mut SoftwareAes128, &Ccmp128Key::new(&KEY), &mut frame)
            .is_ok()
        {
            return "sealed, and it opens by the standard's nonce".into();
        }
        let mut frame = got.get(..length).unwrap_or(&[]).to_vec();
        if opens_without_the_bit(&mut frame) {
            return "sealed, and it opens by a nonce WITHOUT the management bit".into();
        }
    }
    "something else".into()
}

/// Whether the management frame opens by a nonce whose flags are zero.
fn opens_without_the_bit(frame: &mut [u8]) -> bool {
    use oer_protocols_ieee80211_wire::ccmp::protected::ProtectedMpdu;
    let Ok(mpdu) = ProtectedMpdu::parse(frame) else {
        return false;
    };
    let Some(aad) = mpdu.aad(Spp::NotNegotiated) else {
        return false;
    };
    let mut nonce = mpdu.nonce(Spp::NotNegotiated);
    nonce[0] = 0;
    let (start, length) = mpdu.body_range();
    let Some(mic) = frame
        .get(start + length..)
        .and_then(|mic| mic.first_chunk::<8>())
        .copied()
    else {
        return false;
    };
    let Some(body) = frame.get_mut(start..start + length) else {
        return false;
    };
    let key = Ccmp128Key::new(&KEY);
    let Ok(mut keyed) = SoftwareAes128.load(key.aes_key());
    oer_portable_crypto_modes::ccm::open(&mut keyed, &nonce, aad.as_bytes(), body, &mic).is_ok()
}

fn key(cx: &mut Cx<'_>, at: KeyAt, holds: Option<Bit>) -> Result<(), Failure> {
    let device = cx.device(RECEIVER)?;
    let removed = device.call(PairKey::Remove, STEP)?;
    if removed != service::PairKeyIs::Removed {
        return Err(Failure::Fail(format!("the key's removal: {removed:?}")));
    }
    if let Some(management) = holds {
        let is = device.call(PairKey::Install { management, at }, STEP)?;
        if is != service::PairKeyIs::Installed(management) {
            return Err(Failure::Fail(format!("the key's installation: {is:?}")));
        }
    }
    Ok(())
}

/// R9: each row sent [`TIMES`] times into a window of its own.
pub(crate) fn management(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let (set, clear) = (Some(Bit::Set), Some(Bit::Clear));
    let rows = [
        ("c0", Kind::Action, Seal::Open, None),
        ("c1", Kind::Action, Seal::Right, None),
        ("i1", Kind::Action, Seal::Right, set),
        ("i2", Kind::Action, Seal::DamagedMic, set),
        ("i3", Kind::Action, Seal::OtherKey, set),
        ("i4", Kind::Action, Seal::Right, clear),
        ("i5", Kind::Action, Seal::DamagedMic, clear),
        ("d1", Kind::Data, Seal::Right, set),
        ("d2", Kind::Data, Seal::DamagedMic, set),
        ("d3", Kind::Data, Seal::OtherKey, set),
        ("d4", Kind::Data, Seal::Right, clear),
        ("o1", Kind::Action, Seal::ByTheMac, clear),
        ("o2", Kind::Action, Seal::ByTheMac, set),
    ];
    let mut bench = Bench::new();
    let way = Way {
        receiver,
        sender,
        bssid: receiver,
        key_id: 0,
    };
    for (name, kind, seal, holds) in rows {
        key(cx, KeyAt::First, holds)?;
        bench.row(cx, name, kind, seal, way, |octets| octets)?;
    }
    keep(cx, RECEIVER, "management", &bench.table);
    stop_receiver(cx)
}

/// The numbers that no two frames share, and what each row saw.
struct Bench {
    sequence: u16,
    number: u8,
    table: Vec<serde_json::Value>,
}

impl Bench {
    const fn new() -> Self {
        Self {
            sequence: 0x100,
            number: 0,
            table: Vec::new(),
        }
    }

    /// One row: [`TIMES`] frames into a window of its own, each as `makes` leaves it.
    fn row(
        &mut self,
        cx: &mut Cx<'_>,
        name: &str,
        kind: Kind,
        seal: Seal,
        way: Way,
        makes: impl Fn(Vec<u8>) -> Vec<u8>,
    ) -> Result<(), Failure> {
        let group = way.receiver[0] & 1 != 0;
        let mut sent = Vec::new();
        // The frames go beside the window: posted first, so that the receiver listens.
        let window_posted = cx.device(RECEIVER)?.post(service::Window {
            millis: WINDOW_MS,
            record: service::Record::Counts,
        })?;
        std::thread::sleep(std::time::Duration::from_millis(60));
        let mut ends = Vec::new();
        for _ in 0..TIMES {
            self.sequence = self.sequence.wrapping_add(1);
            self.number = self.number.wrapping_add(1);
            let octets = makes(frame(kind, seal, way, self.sequence, self.number));
            let answer: FrameSent = cx.device(SENDER)?.call(
                SendFrame {
                    octets: octets.iter().copied().collect(),
                    cipher: match seal {
                        Seal::ByTheMac => FrameCipher::EntryZero,
                        _ => FrameCipher::AsItIs,
                    },
                    awaits: if group {
                        service::FrameAwaits::Nothing
                    } else {
                        service::FrameAwaits::Ack
                    },
                    before: Default::default(),
                    times: 1,
                    gap_micros: 0,
                },
                STEP,
            )?;
            ends.push(answer);
            sent.push(octets);
        }
        let _counted: service::Windowed = cx.device(RECEIVER)?.wait(window_posted, STEP)?;
        let mut captures = Vec::new();
        for index in 0..service::CAPTURES as u8 {
            match cx.device(RECEIVER)?.call(Captured { index }, STEP)? {
                CapturedIs::Frame(capture) => captures.push(capture),
                CapturedIs::Past(_) => break,
                refused => return Err(Failure::Fail(format!("{name}: {refused:?}"))),
            }
        }
        let seen: Vec<_> = captures
            .iter()
            .map(|capture| {
                // By its packet number, or its body where it has none.
                let of = sent
                    .iter()
                    .find(|sent| seal == Seal::Open || sent.get(24) == capture.octets.get(24));
                let is = of.map_or("of no frame sent".into(), |sent| {
                    what(capture, sent, kind, seal)
                });
                serde_json::json!({
                    "is": is,
                    "rx_state": capture.tail[4],
                    "signal_length": u16::from_le_bytes([capture.tail[0], capture.tail[1]]) & 0x3fff,
                    "dump_length": u16::from_le_bytes([capture.tail[2], capture.tail[3]]) & 0x3fff,
                    "written": capture.written,
                    "protected_bit": capture.octets.get(1).map(|octet| octet & 0x40 != 0),
                    "octets": hex(&capture.octets),
                })
            })
            .collect();
        println!("{name}: {kind:?} {seal:?}: ends {ends:?}");
        for seen in &seen {
            println!("    {seen}");
        }
        self.table.push(serde_json::json!({
            "row": name,
            "ends": format!("{ends:?}"),
            "sent": sent.iter().map(|octets| hex(octets)).collect::<Vec<_>>(),
            "seen": seen,
        }));
        Ok(())
    }
}

/// `frame`, a management frame to the group, with its Management MIC element under [`KEY`], of Key
/// ID 4 (IEEE Std 802.11-2020, 12.5.4.5); `damaged`: of a wrong MIC.
fn with_mic(mut frame: Vec<u8>, damaged: bool) -> Vec<u8> {
    let length = frame.len();
    // The number is the row's own: the Sequence Number, which rises.
    let number = u16::from_le_bytes([frame[22], frame[23]]);
    let ipn = U64::<48>::new(u64::from(number)).expect("sixteen bits are of forty-eight");
    frame.resize(length + MANAGEMENT_MIC_ELEMENT_LEN, 0);
    let key = Ccmp128Key::new(&KEY);
    let length = protect(
        &mut SoftwareAes128,
        IgtkKeyId::Four,
        key.aes_key(),
        ipn,
        &mut frame,
        length,
    )
    .expect("the host protects its own frame");
    assert_eq!(length, frame.len());
    if damaged && let Some(last) = frame.last_mut() {
        *last ^= 1;
    }
    frame
}

fn stand(cx: &mut Cx<'_>, request: Stand) -> Result<[u8; 6], Failure> {
    match cx.device(RECEIVER)?.call(request, STEP)? {
        StandIs::At(address) => Ok(address),
        refused => Err(Failure::Fail(format!("{request:?}: {refused:?}"))),
    }
}

/// R11: a station that joined the sender's network, an access point whose client the sender is, and
/// frames to the station's group.
pub(crate) fn r11(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut bench = Bench::new();
    let mut run = || {
        for _boot in 0..2 {
            r11_boot(cx, &mut bench)?;
        }
        Ok(())
    };
    let ended = run();
    keep(cx, RECEIVER, "r11", &bench.table);
    ended
}

fn r11_boot(cx: &mut Cx<'_>, bench: &mut Bench) -> Result<(), Failure> {
    use {
        Kind::{Action, Data, Deauthentication},
        Seal::{DamagedMic, Open, OtherKey, Right},
    };
    let sender = fresh_sender(cx, None)?;
    let receiver = fresh_receiver(cx, sender)?;
    target(cx, receiver)?;
    let (set, clear) = (Some(Bit::Set), Some(Bit::Clear));
    let rows = [
        ("open, no key", Action, Open, None),
        ("right, no key", Action, Right, None),
        ("open", Action, Open, set),
        ("right", Action, Right, set),
        ("damaged MIC", Action, DamagedMic, set),
        ("another key", Action, OtherKey, set),
        ("right", Deauthentication, Right, set),
        ("damaged MIC", Deauthentication, DamagedMic, set),
        ("another key", Deauthentication, OtherKey, set),
        ("right, the bit clear", Action, Right, clear),
        ("damaged MIC, the bit clear", Action, DamagedMic, clear),
    ];
    for (whose, request, at) in [
        ("joined", Stand::Joined { bssid: sender }, KeyAt::Station),
        ("serves", Stand::Serves, KeyAt::Client),
    ] {
        let address = stand(cx, request)?;
        let way = Way {
            receiver: address,
            sender,
            bssid: match request {
                Stand::Joined { bssid } => bssid,
                Stand::Serves => address,
            },
            key_id: 0,
        };
        for (name, kind, seal, holds) in rows {
            key(cx, at, holds)?;
            let name = format!("{whose}: {name}");
            bench.row(cx, &name, kind, seal, way, |octets| octets)?;
        }
    }
    // To the group of the network that the station joined.
    stand(cx, Stand::Joined { bssid: sender })?;
    let way = Way {
        receiver: [0xff; 6],
        sender,
        bssid: sender,
        key_id: 1,
    };
    key(cx, KeyAt::StationGroup, set)?;
    for (name, damaged) in [("its MIC element", false), ("a damaged MIC element", true)] {
        let name = format!("group: {name}");
        bench.row(cx, &name, Deauthentication, Open, way, |octets| {
            with_mic(octets, damaged)
        })?;
    }
    for (name, seal) in [
        ("sealed under the group key", Right),
        ("sealed, a damaged MIC", DamagedMic),
    ] {
        let name = format!("group: {name}");
        bench.row(cx, &name, Deauthentication, seal, way, |octets| octets)?;
    }
    // The control: the same key opens a Data frame.
    bench.row(cx, "group: Data, right", Data, Right, way, |octets| octets)?;
    stop_receiver(cx)
}

fn hex(octets: &[u8]) -> String {
    octets.iter().map(|octet| format!("{octet:02x}")).collect()
}

/// R10: the access point's TSF beside the system timer.
pub(crate) fn tsf(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let _receiver = fresh_receiver(cx, sender)?;
    let mut table = Vec::new();
    let mut read = |cx: &mut Cx<'_>, request| -> Result<(), Failure> {
        let TsfIs::Read { before, tsf, after } = cx.device(RECEIVER)?.call(request, STEP)? else {
            return Err(Failure::Fail("the TSF is refused".into()));
        };
        println!(
            "timer {before}..{after}, TSF {tsf}: the timer is ahead by {}..{}",
            before.wrapping_sub(tsf),
            after.wrapping_sub(tsf)
        );
        table.push([before, tsf, after]);
        Ok(())
    };
    read(cx, TsfRead::Start)?;
    for _ in 0..3 {
        read(cx, TsfRead::Read)?;
    }
    for _ in 0..7 {
        std::thread::sleep(std::time::Duration::from_secs(10));
        read(cx, TsfRead::Read)?;
    }
    keep(cx, RECEIVER, "tsf", &table);
    stop_receiver(cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const B: [u8; 6] = [2, 0, 0, 0, 0, 2];

    fn capture(octets: &[u8]) -> Capture {
        Capture {
            octets: octets.iter().copied().collect(),
            written: 0,
            tail: [0; 8],
        }
    }

    const WAY: Way = Way {
        receiver: A,
        sender: B,
        bssid: B,
        key_id: 0,
    };

    #[test]
    fn a_capture_is_told_by_what_lies_in_it() {
        for kind in [Kind::Action, Kind::Deauthentication] {
            let frame = |seal| frame(kind, seal, WAY, 1, 1);
            let what = |lies: &[u8], sent: &[u8], seal| what(&capture(lies), sent, kind, seal);
            let right = frame(Seal::Right);
            assert_eq!(what(&right, &right, Seal::Right), "as sent");
            let laid = frame(Seal::ByTheMac);
            assert!(what(&laid, &right, Seal::Right).starts_with("opened"));
            assert!(what(&right, &laid, Seal::ByTheMac).ends_with("standard's nonce"));
            let damaged = frame(Seal::DamagedMic);
            assert_eq!(what(&damaged, &laid, Seal::ByTheMac), "something else");
            assert_eq!(what(&damaged, &damaged, Seal::DamagedMic), "as sent");
        }
    }

    #[test]
    fn a_group_frame_has_its_mic_element_behind_the_body() {
        let to_all = Way {
            receiver: [0xff; 6],
            ..WAY
        };
        let plain = frame(Kind::Deauthentication, Seal::Open, to_all, 0x123, 1);
        let protected = with_mic(plain.clone(), false);
        assert_eq!(protected[..26], plain[..]);
        assert_eq!(protected[26..30], [76, 16, 4, 0]);
        assert_eq!(protected[30..36], [0x30, 0x12, 0, 0, 0, 0]);
        assert_ne!(with_mic(plain, true), protected);
    }
}
