//! The beacons of an access point that protects them: which of them are its own, and what it is lost by.
//!
//! The access point's key for them, the BIGTK, comes in a Message 3 or a Group Message 1. A station that has
//! one drops each beacon of its network that the key does not prove (IEEE Std 802.11-2024, 11.52, 12.6.21).

use oer_portable_crypto_contracts_engine::block::Aes128Engine;
use oer_protocols_ieee80211_core_security_rsn::{
    bip::{BipReceiveError, BipReceiver},
    frames::RsnBigtk,
};
use oer_protocols_ieee80211_wire::address::Bssid;
use oer_protocols_ieee80211_wire::bip::BigtkKeyId;
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::frame::ManagementSubtype;
use oer_protocols_ieee80211_wire::station_beacon::{HtOperationSaid, StaBeaconFrame};

use super::Management;

/// Why a beacon in the name of the station's access point is not its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BeaconRefusal {
    /// It has no Management MIC element.
    Unprotected,
    /// It names a key that the station has not.
    UnknownKey,
    /// Its packet number is none beyond those that came.
    Replayed,
    /// Its MIC does not verify.
    Forged,
}

/// The beacons that were refused since the last one that verified, by their reasons. A count stays at its
/// largest value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BeaconRefusals {
    pub unprotected: u16,
    pub unknown_key: u16,
    pub replayed: u16,
    pub forged: u16,
}

impl BeaconRefusals {
    /// None was.
    pub const NONE: Self = Self {
        unprotected: 0,
        unknown_key: 0,
        replayed: 0,
        forged: 0,
    };

    const fn count(&mut self, why: BeaconRefusal) {
        let count = match why {
            BeaconRefusal::Unprotected => &mut self.unprotected,
            BeaconRefusal::UnknownKey => &mut self.unknown_key,
            BeaconRefusal::Replayed => &mut self.replayed,
            BeaconRefusal::Forged => &mut self.forged,
        };
        *count = count.saturating_add(1);
    }
}

/// What the first beacon that verified has otherwise than the open frames by which the station joined.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BeaconContradiction {
    /// The network is on another channel, or has its secondary channel on the other side.
    Channel,
    /// It has another name.
    Name,
}

/// Whether the station reads its network's beacons, and by what.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BeaconsStand {
    /// As anybody's: the access point gave no key for them, or none came under its key yet.
    Open,
    /// By the access point's key, which proved the last ones.
    Proven,
    /// Not at all: a silence of [`StaLinkPolicy`](crate::link_monitor::StaLinkPolicy) went by in which so many
    /// came and none was proven. The link goes on as the access point answers for it; the station follows no
    /// move of the network meanwhile and hears of no traffic that waits for it.
    Refused(BeaconRefusals),
}

/// How far a frame is believed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Believed {
    /// It is read as any.
    Whole,
    /// It is dropped.
    Not,
    /// It is a beacon that is not the access point's.
    Refused(BeaconRefusal),
}

/// Whether the first beacon that verified was held against what the station joined by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Compared {
    NotYet,
    Done,
}

/// How the access point's beacons prove themselves.
pub(super) enum Beacons {
    /// Not at all: it gave no key for them.
    Open,
    Protected(ProtectedBeacons),
}

/// Under the keys of the access point.
///
/// A renewal gives each station the next key by a handshake of its own, and the access point's beacons go by
/// the one before until all have it. So there are two, by their numbers. The first beacon under the next one
/// ends the one before: the access point uses it no more (IEEE Std 802.11-2024, 12.5.3.5), and who left the
/// network still has it.
pub(super) struct ProtectedBeacons {
    /// The key that the last beacon came under.
    key: BipReceiver<BigtkKeyId>,
    /// The key of a renewal, of another number, under which none has come yet.
    next: Option<BipReceiver<BigtkKeyId>>,
    compared: Compared,
    refused: BeaconRefusals,
    stands: BeaconsStand,
    /// What the application was told of that last.
    told: BeaconsStand,
}

impl Beacons {
    /// The access point's key `bigtk` holds from now on. One that is there already keeps the numbers that it
    /// has seen.
    pub(super) fn install(&mut self, bigtk: &RsnBigtk) {
        match self {
            Self::Open => {
                *self = Self::Protected(ProtectedBeacons {
                    key: BipReceiver::new(bigtk),
                    next: None,
                    compared: Compared::NotYet,
                    refused: BeaconRefusals::NONE,
                    stands: BeaconsStand::Open,
                    told: BeaconsStand::Open,
                });
            }
            Self::Protected(protected) => protected.install(bigtk),
        }
    }

    /// How far `management` is believed of the network at `bssid`; the MIC of a beacon runs on `engine`.
    ///
    /// # Errors
    ///
    /// The engine stopped: whether the beacon is the access point's is not known.
    pub(super) fn believes<E: Aes128Engine>(
        &mut self,
        engine: &mut E,
        management: Management<'_>,
        bssid: Bssid,
    ) -> Result<Believed, E::Stop> {
        let Self::Protected(protected) = self else {
            return Ok(Believed::Whole);
        };
        let header = management.header();
        let names = header.transmitter() == bssid.get() || header.address3() == bssid.get();
        match management.subtype() {
            ManagementSubtype::Beacon if names => {
                let verified = if management.is_of(bssid) {
                    protected.verify(engine, management.frame())?
                } else {
                    Err(BeaconRefusal::Unprotected)
                };
                match verified {
                    Ok(()) => {
                        protected.refused = BeaconRefusals::NONE;
                        protected.stands = BeaconsStand::Proven;
                        Ok(Believed::Whole)
                    }
                    Err(why) => {
                        protected.refused.count(why);
                        Ok(Believed::Refused(why))
                    }
                }
            }
            // One to a group should be dropped (IEEE Std 802.11-2024, 12.6.21). No clause asks for that of one to
            // the station: it is as open, and what it would tell is asked by an SA Query here.
            ManagementSubtype::ProbeResponse if names => Ok(Believed::Not),
            _ => Ok(Believed::Whole),
        }
    }

    pub(super) const fn are_protected(&self) -> bool {
        matches!(self, Self::Protected(_))
    }

    /// A silence went by in which no beacon was proven.
    pub(super) fn fell_silent(&mut self) {
        if let Self::Protected(protected) = self
            && protected.refused != BeaconRefusals::NONE
            && !matches!(protected.stands, BeaconsStand::Refused(_))
        {
            protected.stands = BeaconsStand::Refused(protected.refused);
        }
    }

    /// How they stand, where the application was told otherwise last.
    pub(super) fn news(&mut self) -> Option<BeaconsStand> {
        let Self::Protected(protected) = self else {
            return None;
        };
        let news = protected.stands != protected.told;
        protected.told = protected.stands;
        news.then_some(protected.stands)
    }

    /// The beacons that were refused since the last one that verified.
    pub(super) const fn refused(&self) -> BeaconRefusals {
        match self {
            Self::Open => BeaconRefusals::NONE,
            Self::Protected(protected) => protected.refused,
        }
    }

    /// The first beacon that verified is held against the channel on which the station `stands` and the name
    /// that it `asked` for: what the station joined by was open, and it has no other validation of the channel
    /// (IEEE Std 802.11-2024, 11.52). `None`: they agree, or it was done before.
    ///
    /// **A network that has narrowed since does not contradict.** An access point on our primary channel whose
    /// beacon has no secondary channel operates at 20 MHz, as it has to where it finds that 40 MHz is not
    /// permitted any more (11.15.12), between our scan and its beacon too. The station follows that as any later
    /// change of the width. Another primary channel contradicts, and so does, where the station is at 40 MHz, a
    /// secondary channel on the other side.
    ///
    /// A hidden name, empty or of zeroes, says nothing.
    pub(super) fn contradicts(
        &mut self,
        beacon: &StaBeaconFrame<'_>,
        stands: Channel,
        asked: &[u8],
    ) -> Option<BeaconContradiction> {
        let Self::Protected(ProtectedBeacons { compared, .. }) = self else {
            return None;
        };
        if core::mem::replace(compared, Compared::Done) == Compared::Done {
            return None;
        }
        let elsewhere = match beacon.observation.primary {
            Some(primary) => primary != Ok(stands.primary()),
            None => false,
        };
        let other_side = match beacon.observation.operation.ht {
            HtOperationSaid::Operates { width, .. } => {
                width != ChannelWidth::Mhz20
                    && stands.width() != ChannelWidth::Mhz20
                    && width != stands.width()
            }
            HtOperationSaid::Nothing => false,
        };
        if elsewhere || other_side {
            return Some(BeaconContradiction::Channel);
        }
        let name = beacon
            .ssid
            .filter(|name| name.iter().any(|octet| *octet != 0));
        name.is_some_and(|name| name != asked)
            .then_some(BeaconContradiction::Name)
    }
}

impl ProtectedBeacons {
    fn install(&mut self, bigtk: &RsnBigtk) {
        for key in [Some(&mut self.key), self.next.as_mut()]
            .into_iter()
            .flatten()
        {
            if key.is(bigtk) {
                key.rekey(bigtk);
                return;
            }
        }
        let last = self.next.as_mut().unwrap_or(&mut self.key);
        if last.key_id() == bigtk.key_id() {
            // Its number was given anew: nothing comes under the one that had it.
            last.rekey(bigtk);
            return;
        }
        if let Some(last) = self.next.take() {
            self.key = last;
        }
        self.next = Some(BipReceiver::new(bigtk));
    }

    fn verify<E: Aes128Engine>(
        &mut self,
        engine: &mut E,
        frame: &[u8],
    ) -> Result<Result<(), BeaconRefusal>, E::Stop> {
        if let Some(next) = &mut self.next {
            match refusal(next.verify(engine, frame))? {
                Err(BeaconRefusal::UnknownKey) => {}
                Err(why) => return Ok(Err(why)),
                Ok(()) => {
                    if let Some(next) = self.next.take() {
                        self.key = next;
                    }
                    return Ok(Ok(()));
                }
            }
        }
        refusal(self.key.verify(engine, frame))
    }
}

fn refusal<S>(verified: Result<(), BipReceiveError<S>>) -> Result<Result<(), BeaconRefusal>, S> {
    use oer_protocols_ieee80211_core_security_cipher::bip::BipError;
    Ok(Err(match verified {
        Ok(()) => return Ok(Ok(())),
        Err(BipReceiveError::Replay) => BeaconRefusal::Replayed,
        Err(BipReceiveError::Frame(error)) => match error {
            BipError::Truncated | BipError::NotManagement | BipError::MissingManagementMic => {
                BeaconRefusal::Unprotected
            }
            BipError::UnknownKeyId => BeaconRefusal::UnknownKey,
            BipError::InvalidMic => BeaconRefusal::Forged,
            BipError::Engine(stop) => return Err(stop),
        },
    }))
}
