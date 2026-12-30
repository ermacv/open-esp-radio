//! Units over several of a receiver's buffers, from an access point that this board is by its address alone:
//! QoS Data from the DS with an A-MSDU of numbered MSDUs, open or sealed in software, and a Probe Response
//! longer than a buffer.
use super::transmit::Sender;
use super::{Failure, OpenMac, Timer, service};
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_cipher::ccmp_mpdu::CcmpAssociation;
use oer_protocols_ieee80211_wire::security::Spp;
use service::{JoinedKind, JoinedSent, SendJoined};

/// The longest frame, with the room of its MIC.
const ROOM: usize = 4_000;
/// The attempts of a frame: a receiver that has it already takes it for a retry.
const ATTEMPTS: u8 = 60;
static FRAME: static_cell::ConstStaticCell<[u8; ROOM]> =
    static_cell::ConstStaticCell::new([0; ROOM]);

pub(super) type Room = Option<&'static mut [u8; ROOM]>;

/// The place of a frame, once a boot.
pub(super) fn room() -> Room {
    FRAME.try_take()
}

/// What is written behind each other.
struct Written<'f> {
    room: &'f mut [u8],
    at: usize,
}

impl Written<'_> {
    fn put(&mut self, octets: impl IntoIterator<Item = u8>) -> Option<()> {
        for octet in octets {
            *self.room.get_mut(self.at)? = octet;
            self.at = self.at.saturating_add(1);
        }
        Some(())
    }
}

/// Unit `unit` of `asked` in `room`: its length.
fn unit(
    room: &mut [u8],
    asked: &SendJoined,
    (to, own): ([u8; 6], [u8; 6]),
    unit: u16,
) -> Option<usize> {
    let mut frame = Written { room, at: 0 };
    if let JoinedKind::Rts = asked.kind {
        frame.put([0xb4, 0, 0, 0])?;
        frame.put([0x02, 0, 0, 0, 0, 0x77])?;
        frame.put(own)?;
        frame.put((frame.at..usize::from(asked.payload)).map(|_| 0))?;
        return Some(frame.at);
    }
    let sequence = asked.sequence.wrapping_add(unit).wrapping_shl(4);
    let (control, sealed) = match asked.kind {
        JoinedKind::Data => match asked.sealed_from {
            Some(from) => ([0x88, 0x42], Some(from.saturating_add(u64::from(unit)))),
            None => ([0x88, 0x02], None),
        },
        JoinedKind::ProbeResponse | JoinedKind::Rts => ([0x50, 0], None),
    };
    frame.put(control)?;
    frame.put([0, 0])?;
    frame.put(to.into_iter().chain(own).chain(own))?;
    frame.put(sequence.to_le_bytes())?;
    if let JoinedKind::ProbeResponse = asked.kind {
        // Timestamp, interval, capabilities, the network's name, and elements of a vendor's to the length.
        frame.put([0; 8])?;
        frame.put([100, 0, 1, 0, 0])?;
        frame.put([u8::try_from(service::JOINED_SSID.len()).ok()?])?;
        frame.put(service::JOINED_SSID.iter().copied())?;
        let mut left = usize::from(asked.payload).checked_sub(frame.at)?;
        while left > 6 {
            let body = left.saturating_sub(2).min(255);
            frame.put([221, body as u8])?;
            frame.put((0..body).map(|at| at as u8))?;
            left = left.saturating_sub(body).saturating_sub(2);
        }
        return Some(frame.at);
    }
    frame.put([0x80, 0])?;
    if let Some(pn) = sealed {
        let [p0, p1, p2, p3, p4, p5, _, _] = pn.to_le_bytes();
        frame.put([p0, p1, 0, 0x20, p2, p3, p4, p5])?;
    }
    let msdus = u16::from(asked.msdus);
    for at in 0..msdus {
        let number = asked
            .first
            .wrapping_add(unit.wrapping_mul(msdus))
            .wrapping_add(at);
        frame.put(to.into_iter().chain(own))?;
        frame.put(asked.payload.saturating_add(8).to_be_bytes())?;
        frame.put([0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0xb5])?;
        let [low, high] = number.to_le_bytes();
        frame.put((0..asked.payload).map(|octet| match octet {
            0 => low,
            1 => high,
            _ => (octet as u8).wrapping_add(low),
        }))?;
        if at.saturating_add(1) < msdus {
            let over = usize::from(asked.payload).saturating_add(22) % 4;
            frame.put((over..4).map(|_| 0).take(if over == 0 { 0 } else { 4 }))?;
        }
    }
    let Some(_) = sealed else {
        return Some(frame.at);
    };
    frame.put([0; 8])?;
    let length = frame.at;
    // The port's probe's first key.
    let key = Ccmp128Key::new(&[0x31; 16]);
    CcmpAssociation::new(Spp::NotNegotiated)
        .seal(&mut SoftwareAes128, &key, frame.room.get_mut(..length)?)
        .ok()?;
    Some(length)
}

/// The units of `asked`, one behind another, each until it is acknowledged.
pub(super) async fn send(
    sender: &mut Sender<'_, '_>,
    access: &mut OpenMac,
    timer: &(impl Timer + oer_portable_time_contracts_settle::SettleCounter),
    addresses: ([u8; 6], [u8; 6]),
    (room, asked): (&mut Room, SendJoined),
) -> Result<JoinedSent, Failure> {
    let Some(room) = room else {
        return Ok(JoinedSent::NoSuchFrame);
    };
    let (mut acknowledged, mut retried, mut octets) = (0_u16, 0_u16, 0);
    for at in 0..asked.units {
        let Some(length) = unit(&mut **room, &asked, addresses, at) else {
            return Ok(JoinedSent::NoSuchFrame);
        };
        octets = u16::try_from(length).unwrap_or(u16::MAX);
        let attempts = match asked.kind {
            JoinedKind::Rts => 1,
            JoinedKind::Data | JoinedKind::ProbeResponse => ATTEMPTS,
        };
        for attempt in 0..attempts {
            if attempt == 1 {
                retried = retried.saturating_add(1);
                if let Some(control) = room.get_mut(1) {
                    *control |= 0x08;
                }
            }
            let ended = sender
                .frame(access, timer, (length, service::Rate::Ofdm24M), |offset| {
                    room.get(offset).copied().unwrap_or(0)
                })
                .await?;
            if ended == service::FrameEnd::Acknowledged {
                acknowledged = acknowledged.saturating_add(1);
                break;
            }
        }
    }
    Ok(JoinedSent::Sent {
        acknowledged,
        retried,
        octets,
    })
}
