//! The network of the test: an access point on one channel, which answers the station's frames.

use oer_protocols_ieee80211_testing_model::engines::{Unstopped, software};
use std::vec::Vec;

use oer_portable_crypto_contracts_engine::Aes128Key;
use oer_portable_crypto_modes::rfc3394::wrap;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::Channel;
use oer_protocols_ieee80211_core_security_cipher::key_data::RsnKeyData;
use oer_protocols_ieee80211_core_security_rsn::frames::RsnTxFrame;
use oer_protocols_ieee80211_core_security_rsn::sae::SaePassword;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::SaeCredential;
use oer_protocols_ieee80211_core_security_rsn::sae::token::{SaeTokenDerivation, SaeTokenProgress};
use oer_protocols_ieee80211_core_security_rsn::{Pmk, PtkContext};
use oer_protocols_ieee80211_wire::eapol::{Nonce, ReplayCounter};
use oer_protocols_ieee80211_wire::security::rsn::Akm;

use crate::ether::End;

pub const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
pub const BSSID: [u8; 6] = [2, 0, 0, 0, 0, 2];
pub const SSID: &[u8] = b"open-net";
/// The network's channel, the second of the station's two.
pub const NETWORK_ON: u8 = 6;
/// How long an access point waits for a Message 2 before it says its Message 1 again.
pub const REPEATS: Duration = Duration::from_millis(100);
/// How often it says it at the most.
const MESSAGES: u8 = 4;

/// How the network protects its links.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Network {
    Open,
    /// WPA2 with a key that both sides have: a link stands as the handshake's last message was
    /// delivered, which an end of the station's lane says.
    Wpa2,
    /// Both, of a radio of ours alone.
    Wpa2AndWpa3,
    /// Both, SAE in an element that overrides the RSN element.
    Overridden,
    /// Both, whose access point says that the network's transition is over.
    TransitionOver,
    /// WPA3, of a radio of ours alone: this network shows it and answers no Commit.
    Wpa3,
}

/// The Message 1 that the access point says next.
struct Due {
    at: Instant,
    left: u8,
}

/// The access point, or another radio.
pub struct Air {
    pub is: Network,
    /// It is on the air.
    pub there: bool,
    /// It takes every Authentication, or refuses it.
    pub admits: bool,
    /// How far behind its Association Response its first Message 1 lies.
    spacing: Duration,
    message1: Option<Due>,
    /// How many Messages 1 it said, which is the Replay Counter of the last.
    pub said: u8,
    /// What our own access point sent ([`Self::answered`]).
    pub sent: Vec<(u8, u8)>,
    /// The air that another radio of ours is on, in place of this network.
    pub ether: Option<End>,
}

impl Air {
    pub fn new(is: Network, spacing: Duration) -> Self {
        Self {
            is,
            there: true,
            admits: true,
            spacing,
            message1: None,
            said: 0,
            sent: Vec::new(),
            ether: None,
        }
    }

    /// The same, or the air with another radio of ours.
    pub fn over(self, ether: Option<End>) -> Self {
        Self { ether, ..self }
    }

    /// `mpdu` went on `on` at `now`: whether another radio of ours is to hear it.
    pub fn goes(&self, now: Instant, on: Channel, mpdu: &[u8]) -> bool {
        let Some(end) = &self.ether else {
            return false;
        };
        end.sends(now, on, mpdu);
        true
    }

    /// What it answers to a frame of the station's that went `on` a channel at `now`.
    pub fn hears(&mut self, now: Instant, on: Channel, mpdu: &[u8]) -> Option<Vec<u8>> {
        if !self.there || on.number() != NETWORK_ON {
            return None;
        }
        let privacy = if self.is == Network::Wpa2 { 0x10 } else { 0 };
        match mpdu[0] {
            0x40 => Some(self.beacon()),
            0xb0 if self.is == Network::Wpa3 => None,
            0xb0 => {
                self.message1 = None;
                let mut answer = from_the_network(0xb0);
                let status = u8::from(!self.admits);
                answer.extend([0, 0, 2, 0, status, 0]);
                Some(answer)
            }
            0x00 => {
                if self.is == Network::Wpa2 {
                    self.message1 = Some(Due {
                        at: now.saturating_add(self.spacing),
                        left: MESSAGES,
                    });
                }
                let mut answer = from_the_network(0x10);
                answer.extend([0x21 | privacy, 0x04, 0, 0, 0x2a, 0xc0]);
                Some(answer)
            }
            0xa0 | 0xc0 => {
                self.message1 = None;
                None
            }
            // Message 2 is answered with Message 3, and Message 4 with nothing.
            0x08 if mpdu[24..32] == EAPOL && mpdu[24 + 8 + 5] & 0x02 == 0 => {
                self.message1 = None;
                Some(message3(self.said))
            }
            _ => None,
        }
    }

    /// Our own access point sent `mpdu`: a management frame but a beacon is kept.
    pub fn answered(&mut self, mpdu: &[u8]) {
        if mpdu[0] & 0x0c == 0 && mpdu[0] != 0x80 {
            self.sent.push((mpdu[0], mpdu[9]));
        }
    }

    /// When it says something by itself.
    pub fn deadline(&self) -> Option<Instant> {
        self.message1.as_ref().map(|due| due.at)
    }

    /// The Message 1 that is due at `now`.
    pub fn due(&mut self, now: Instant) -> Option<Vec<u8>> {
        let due = self.message1.take_if(|due| due.at <= now)?;
        if !self.there {
            return None;
        }
        if let Some(left @ 1..) = due.left.checked_sub(1) {
            self.message1 = Some(Due {
                at: now.saturating_add(REPEATS),
                left,
            });
        }
        Some(self.message1())
    }

    /// Its Message 1 now.
    pub fn message1(&mut self) -> Vec<u8> {
        self.said += 1;
        let counter = ReplayCounter::new(self.said.into());
        let message = RsnTxFrame::<512>::message1(Akm::Psk, Eui48::new(OWN), counter, ANONCE);
        eapol(message.unwrap().as_bytes())
    }

    pub fn beacon(&self) -> Vec<u8> {
        let mut beacon = from_the_network(0x80);
        beacon[4..10].copy_from_slice(&[0xff; 6]);
        beacon.extend([0; 8]);
        let privacy = match self.is {
            Network::Wpa2 | Network::Wpa3 => 0x10,
            _ => 0,
        };
        beacon.extend([100, 0, 1 | privacy, 0, 0, u8::try_from(SSID.len()).unwrap()]);
        beacon.extend_from_slice(SSID);
        beacon.extend([1, 4, 0x82, 0x84, 0x8b, 0x96, 3, 1, NETWORK_ON]);
        if self.is == Network::Wpa2 {
            beacon.extend(RSN);
        }
        if self.is == Network::Wpa3 {
            beacon.extend(RSN_OF_SAE);
            beacon.extend(RSNXE);
        }
        beacon
    }

    /// It sends the station away.
    pub fn farewell(&mut self) -> Vec<u8> {
        self.message1 = None;
        let mut farewell = from_the_network(0xc0);
        farewell.extend([3, 0]);
        farewell
    }
}

/// The header of a frame of the network's to the station.
fn from_the_network(control: u8) -> Vec<u8> {
    let mut frame = std::vec![control, 0, 0, 0];
    for address in [OWN, BSSID, BSSID] {
        frame.extend(address);
    }
    frame.extend([0, 0]);
    frame
}

const RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];
/// SAE, with protected management frames required.
const RSN_OF_SAE: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 8, 0xc0, 0,
];
/// Hash to element.
const RSNXE: [u8; 3] = [244, 1, 0x20];
pub const PMK: [u8; 32] = [7; 32];
const ANONCE: Nonce = Nonce::new([4; 32]);
/// What [`Same`] draws.
const SNONCE: Nonce = Nonce::new([
    3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 0x50, 0x6f, 0x9a,
    0, 0, 0x29,
]);

/// The LLC/SNAP header of EAPOL.
const EAPOL: [u8; 8] = [0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e];

fn eapol(message: &[u8]) -> Vec<u8> {
    let mut frame = from_the_network(0x08);
    frame[1] = 0x02;
    frame.extend(EAPOL);
    frame.extend_from_slice(message);
    frame
}

fn message3(said: u8) -> Vec<u8> {
    let ptk = Pmk::from_bytes(PMK)
        .derive_ptk(
            Akm::Psk,
            PtkContext {
                authenticator_address: Eui48::new(BSSID),
                supplicant_address: Eui48::new(OWN),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
            &mut software(),
        )
        .done();
    let mut plain = RSN.to_vec();
    plain.extend([0xdd, 22, 0, 0x0f, 0xac, 1, 1, 0]);
    plain.extend([0x99; 16]);
    plain.extend([0xdd, 0]);
    let mut data = RsnKeyData::new();
    let data = data.plaintext(&plain).unwrap();
    let kek = Aes128Key::copy_from(ptk.kek().as_bytes());
    let Ok(()) = wrap(&mut software().aes, &kek, data) else {
        panic!("the key data is whole blocks");
    };
    let message = RsnTxFrame::<512>::message3(
        Akm::Psk,
        Eui48::new(OWN),
        ReplayCounter::new(u64::from(said) + 1),
        ANONCE,
        [0; 8],
        data,
    );
    let message = message.unwrap().authenticate(&ptk, &mut software());
    eapol(message.unwrap().as_bytes())
}

/// The frames of our own network's clients, each by the last octet of its address.
pub mod client {
    use std::vec::Vec;

    use crate::both::{ACCESS_POINT, OWN_SSID};

    fn frame(control: [u8; 2], from: u8, body: &[u8]) -> Vec<u8> {
        let client = [2, 0, 0, 0, 1, from];
        let mut frame = [&control[..], &[0, 0], &ACCESS_POINT, &client, &ACCESS_POINT].concat();
        frame.extend([0, 0]);
        frame.extend_from_slice(body);
        frame
    }

    pub fn authenticates(from: u8) -> Vec<u8> {
        frame([0xb0, 0], from, &[0, 0, 1, 0, 0, 0])
    }

    /// A Commit by hash to element. Its element is the curve's base point, so its sender knows no password.
    pub fn commits(from: u8) -> Vec<u8> {
        // SOURCE: NIST SP 800-186, 3.2.1.3, P-256, the point G.
        const BASE: [u8; 64] = [
            0x6b, 0x17, 0xd1, 0xf2, 0xe1, 0x2c, 0x42, 0x47, 0xf8, 0xbc, 0xe6, 0xe5, 0x63, 0xa4,
            0x40, 0xf2, 0x77, 0x03, 0x7d, 0x81, 0x2d, 0xeb, 0x33, 0xa0, 0xf4, 0xa1, 0x39, 0x45,
            0xd8, 0x98, 0xc2, 0x96, 0x4f, 0xe3, 0x42, 0xe2, 0xfe, 0x1a, 0x7f, 0x9b, 0x8e, 0xe7,
            0xeb, 0x4a, 0x7c, 0x0f, 0x9e, 0x16, 0x2b, 0xce, 0x33, 0x57, 0x6b, 0x31, 0x5e, 0xce,
            0xcb, 0xb6, 0x40, 0x68, 0x37, 0xbf, 0x51, 0xf5,
        ];
        let body = [&[3, 0, 1, 0, 126, 0, 19, 0][..], &[from; 32], &BASE].concat();
        frame([0xb0, 0], from, &body)
    }

    pub fn associates(from: u8) -> Vec<u8> {
        let mut body = std::vec![0x21, 0x04, 10, 0, 0, u8::try_from(OWN_SSID.len()).unwrap()];
        body.extend_from_slice(OWN_SSID);
        body.extend([1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
        frame([0, 0], from, &body)
    }

    pub fn data(from: u8) -> Vec<u8> {
        frame(
            [0x08, 0x01],
            from,
            &[0xaa, 0xaa, 3, 0, 0, 0, 8, 0, 1, 2, 3, 4],
        )
    }

    pub fn leaves(from: u8) -> Vec<u8> {
        frame([0xa0, 0], from, &[8, 0])
    }
}

/// The password of the networks with SAE.
pub const PASSWORD: &[u8] = b"a long password";

/// The password's credential for [`SSID`], derived once.
pub fn credential() -> SaeCredential {
    let password = SaePassword::new(PASSWORD).unwrap();
    let mut derivation = SaeTokenDerivation::new(SSID, &password, None, &mut software()).unwrap();
    loop {
        let completion = oer_portable_crypto_software_curve::run(derivation.operation().unwrap());
        if let SaeTokenProgress::Derived(token) = derivation.completed(completion).unwrap() {
            return SaeCredential { password, token };
        }
    }
}
