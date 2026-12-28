//! The group keys that wait at a connected station, each set with the answer that it is owed.
//!
//! A key message is unwrapped in the step that verifies it, and its keys are installed in front of the answer to it.
//! While an earlier answer is out or a renewal runs, they wait here. There are **two places, one a kind of message**:
//!
//! - the group keys of the **Message 3** that came again last, whose answer is a Message 4;
//! - those of the last **Group Message 1**, whose answer is a Group Message 2.
//!
//! **A third message takes the place of the waiting one of its kind**, and never of the other kind: the authenticator,
//! which counts on, waits for the answer to its last alone, and the older set was never installed. So of any
//! number of messages the last of each kind is answered, in the order in which the two came, which is that of their
//! counters: the two kinds share the supplicant's one replay frontier.
//!
//! The vendor checks the increasing replay counter in
//! [`wpa.c:2238`], sends each new group response in [`wpa.c:1847`], and handles
//! the group TX callback in [`wpa.c:3072–3076`]. It processes a new frame
//! immediately. Our D4 connection boundary is `Ended(Delivered)` of M4, so an
//! authenticated successor waits at most for the current M4/GM2 TX terminal.
//! M3 and GM1 share the vendor's `sm->rx_replay_counter`, as here.
//!
//! In Connected there is no station timer of a group rekey. The vendor's
//! [`group exchange`] processes GM1 immediately, its [`TX callback`] only
//! clears the group flag, and [`wpa_sm_cancel_auth_timeout`] is empty.
//! Waiting is bounded by the port's terminal contract: its watchdog must
//! eventually yield Ended, Withdrawn, or Indeterminate. Failed delivery does
//! not make the station disconnect; that decision belongs to the AP. Before
//! connection, the original D4 M1/M3 response deadline remains authoritative
//! and replacing the keys of a waiting M3 never extends it.
//!
//! [`wpa.c:2238`]: https://github.com/espressif/esp-idf/blob/7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe/components/wpa_supplicant/src/rsn_supp/wpa.c#L2238
//! [`wpa.c:1847`]: https://github.com/espressif/esp-idf/blob/7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe/components/wpa_supplicant/src/rsn_supp/wpa.c#L1847
//! [`wpa.c:3072–3076`]: https://github.com/espressif/esp-idf/blob/7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe/components/wpa_supplicant/src/rsn_supp/wpa.c#L3072-L3076
//! [`group exchange`]: https://github.com/espressif/esp-idf/blob/7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe/components/wpa_supplicant/src/rsn_supp/wpa.c#L1885-L1905
//! [`TX callback`]: https://github.com/espressif/esp-idf/blob/7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe/components/wpa_supplicant/src/rsn_supp/wpa.c#L3072-L3076
//! [`wpa_sm_cancel_auth_timeout`]: https://github.com/espressif/esp-idf/blob/7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe/components/wpa_supplicant/src/rsn_supp/wpa.c#L79-L82

use super::{EapolProtection, RsnGroupKeyInstallRequest};

/// The keys of one message, and how it came: its answer goes the same way.
pub(super) struct Arrived {
    pub(super) keys: RsnGroupKeyInstallRequest,
    pub(super) protection: EapolProtection,
}

/// The two places. They end with their link.
pub(super) enum WaitingKeys {
    Empty,
    Message3(Arrived),
    GroupMessage1(Arrived),
    Both { message3: Arrived, group: Arrived },
}

impl WaitingKeys {
    fn out(&mut self) -> Self {
        core::mem::replace(self, Self::Empty)
    }

    /// The keys of a Message 3 that came again, in the place of the last one's.
    pub(super) fn message3(&mut self, message3: Arrived) {
        *self = match self.out() {
            Self::Empty | Self::Message3(_) => Self::Message3(message3),
            Self::GroupMessage1(group) | Self::Both { group, .. } => Self::Both { message3, group },
        };
    }

    /// The keys of a Group Message 1, in the place of the last one's.
    pub(super) fn group(&mut self, group: Arrived) {
        *self = match self.out() {
            Self::Empty | Self::GroupMessage1(_) => Self::GroupMessage1(group),
            Self::Message3(message3) | Self::Both { message3, .. } => {
                Self::Both { message3, group }
            }
        };
    }

    /// Those that came first, taken out.
    pub(super) fn next(&mut self) -> Option<Arrived> {
        let (next, rest) = match self.out() {
            Self::Empty => return None,
            Self::Message3(keys) | Self::GroupMessage1(keys) => (keys, Self::Empty),
            Self::Both { message3, group } => {
                if group.keys.replay_counter() < message3.keys.replay_counter() {
                    (group, Self::Message3(message3))
                } else {
                    (message3, Self::GroupMessage1(group))
                }
            }
        };
        *self = rest;
        Some(next)
    }
}
