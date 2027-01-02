//! The keys of a network's group, and when others take their place (IEEE Std 802.11-2024, 12.7.7 and 12.7.10.2.3).
//!
//! Who was a member knows them, so they change behind one that left, and by time. Each client whose port is open is told of
//! the next ones, and once all of them know these the engine changes the key that the group's frames go under: until then
//! all go under the last one, which a client keeps beside the next, so nobody misses a frame.

use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_security_rsn::frames::{RsnGtk, RsnIgtk};
use oer_protocols_ieee80211_wire::bip::IgtkKeyId;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;

use crate::client::{Ended, Knows, Names, Numbers};
use crate::policy::GroupRenewal;

/// The two identifiers that the GTK takes by turns, and the IGTK's.
const FIRST: Identifiers = Identifiers {
    gtk: match GroupKeyId::new(1) {
        Some(gtk) => gtk,
        None => panic!("1 is a group key's identifier"),
    },
    igtk: IgtkKeyId::Four,
};
const SECOND: Identifiers = Identifiers {
    gtk: match GroupKeyId::new(2) {
        Some(gtk) => gtk,
        None => panic!("2 is a group key's identifier"),
    },
    igtk: IgtkKeyId::Five,
};

#[derive(Clone, Copy)]
struct Identifiers {
    gtk: GroupKeyId,
    igtk: IgtkKeyId,
}

/// The keys that a client is told of together.
pub(crate) struct GroupKeys {
    pub gtk: RsnGtk,
    /// The one owner of the IGTK. Each client that protects its management frames is told of it, and the access point
    /// sends no group-addressed frame under it: none of its packet numbers is ever used. It changes with the other, since
    /// a client believes a farewell to everybody that it signs.
    pub igtk: RsnIgtk,
}

impl GroupKeys {
    fn draw<R: RandomSource>(of: Identifiers, random: &mut R) -> Result<Self, RandomRefused> {
        Ok(Self {
            gtk: RsnGtk::draw(of.gtk, random)?,
            igtk: RsnIgtk::draw(of.igtk, random)?,
        })
    }

    /// The identifiers of those behind these.
    fn others(&self) -> Identifiers {
        if self.gtk.key_id() == FIRST.gtk {
            SECOND
        } else {
            FIRST
        }
    }

    fn network_key(&self) -> NetworkKey {
        NetworkKey {
            key_id: self.gtk.key_id(),
            key: self.gtk.install_key(),
        }
    }
}

/// The key of a protected network's group, for the engine.
pub(crate) struct NetworkKey {
    pub key_id: GroupKeyId,
    pub key: Ccmp128Key,
}

/// The group's keys of a run that protects its links.
pub(crate) struct NetworkKeys {
    /// The group's frames go under these.
    in_use: GroupKeys,
    renewal: Renewal,
}

/// Where the change of the keys stands. There is one at a time.
enum Renewal {
    /// The network is not up, and no time is counted.
    Unserved,
    /// Nobody left. Then they change by time.
    Rests(Instant),
    /// A client left that knows them. Others may follow until then, and be of the same change: the first one's time does not
    /// move, or a network whose clients come and go without end would never change its keys.
    Gathers(Instant),
    /// Each client is told of these.
    Tells(GroupKeys, Behind),
    /// All know them, and the engine changes the key.
    Changes(GroupKeys, Behind),
}

/// Whether a client left during a change that had been told of the next keys: another change follows.
#[derive(Clone, Copy)]
enum Behind {
    Nobody,
    OneLeft,
}

/// What the keys ask for at a step.
pub(crate) enum Renews {
    Nothing,
    /// Each client is to be told of the next ones from here on.
    Begins,
    /// The engine is to change the key.
    Changes(NetworkKey),
}

/// The keys as a step of a client needs them.
#[derive(Clone, Copy)]
pub(crate) struct Group<'m> {
    /// A Message 3 brings these.
    pub in_use: &'m GroupKeys,
    /// A Group Message 1 does, where an open client does not know them.
    pub newest: &'m GroupKeys,
    /// Whether those in use are the newest.
    pub names: Names,
    /// Where the last packet number under the newest is from.
    pub numbers: Numbers,
}

impl NetworkKeys {
    pub(super) fn draw<R: RandomSource>(random: &mut R) -> Result<Self, RandomRefused> {
        Ok(Self {
            in_use: GroupKeys::draw(FIRST, random)?,
            renewal: Renewal::Unserved,
        })
    }

    /// For the engine, as it starts the BSS.
    pub(super) fn first(&self) -> NetworkKey {
        self.in_use.network_key()
    }

    /// As a step of a client needs them.
    pub(super) const fn now(&self) -> Group<'_> {
        let in_use = &self.in_use;
        let (newest, names, numbers) = match &self.renewal {
            Renewal::Unserved | Renewal::Rests(_) | Renewal::Gathers(_) => {
                (in_use, Names::Newest, Numbers::Engines)
            }
            // No frame went under them yet.
            Renewal::Tells(next, _) => (next, Names::Older, Numbers::None),
            // Whether one did, the end of the change says.
            Renewal::Changes(next, _) => (next, Names::Older, Numbers::Unsettled),
        };
        Group {
            in_use,
            newest,
            names,
            numbers,
        }
    }

    /// When they next need a step without an input.
    pub(super) const fn deadline(&self) -> Option<Instant> {
        match self.renewal {
            Renewal::Rests(until) | Renewal::Gathers(until) => Some(until),
            Renewal::Unserved | Renewal::Tells(..) | Renewal::Changes(..) => None,
        }
    }

    /// The step at `now` of a network that serves: `ended` is what became of its clients since the last one, and
    /// `knows` whether the engine may change the key as far as they go.
    ///
    /// Where the random source refuses, the keys stay, and are asked for again as behind a client that left.
    pub(super) fn step<R: RandomSource>(
        &mut self,
        now: Instant,
        (ended, knows): (Ended, Knows),
        policy: &GroupRenewal,
        random: &mut R,
    ) -> Renews {
        let gathered = now.saturating_add(policy.behind_a_leave.get());
        match (&mut self.renewal, ended) {
            (Renewal::Unserved, _) => {
                self.renewal = Renewal::Rests(now.saturating_add(policy.every.get()));
                return Renews::Nothing;
            }
            (rests @ Renewal::Rests(_), Ended::Knowing) => {
                *rests = Renewal::Gathers(gathered);
                return Renews::Nothing;
            }
            (Renewal::Tells(_, behind) | Renewal::Changes(_, behind), Ended::Knowing) => {
                *behind = Behind::OneLeft;
            }
            (_, Ended::Nobody | Ended::Knowing) => {}
        }
        if self.deadline().is_some_and(|until| until <= now) {
            self.renewal = match GroupKeys::draw(self.in_use.others(), random) {
                Ok(next) => Renewal::Tells(next, Behind::Nobody),
                Err(RandomRefused) => Renewal::Gathers(gathered),
            };
            return match self.renewal {
                Renewal::Tells(..) => Renews::Begins,
                Renewal::Unserved
                | Renewal::Rests(_)
                | Renewal::Gathers(_)
                | Renewal::Changes(..) => Renews::Nothing,
            };
        }
        if knows == Knows::NotYet {
            return Renews::Nothing;
        }
        match core::mem::replace(&mut self.renewal, Renewal::Unserved) {
            Renewal::Tells(next, behind) => {
                let key = next.network_key();
                self.renewal = Renewal::Changes(next, behind);
                Renews::Changes(key)
            }
            other @ (Renewal::Unserved
            | Renewal::Rests(_)
            | Renewal::Gathers(_)
            | Renewal::Changes(..)) => {
                self.renewal = other;
                Renews::Nothing
            }
        }
    }

    /// The engine changed the key at `now`: the last ones are erased with this.
    pub(super) fn changed(&mut self, now: Instant, policy: &GroupRenewal) {
        match core::mem::replace(&mut self.renewal, Renewal::Unserved) {
            Renewal::Changes(next, behind) => {
                self.in_use = next;
                self.renewal = match behind {
                    Behind::Nobody => Renewal::Rests(now.saturating_add(policy.every.get())),
                    Behind::OneLeft => {
                        Renewal::Gathers(now.saturating_add(policy.behind_a_leave.get()))
                    }
                };
            }
            // No other state asked for it.
            other @ (Renewal::Unserved
            | Renewal::Rests(_)
            | Renewal::Gathers(_)
            | Renewal::Tells(..)) => self.renewal = other,
        }
    }
}
