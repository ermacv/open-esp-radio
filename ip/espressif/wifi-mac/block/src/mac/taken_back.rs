//! The words `hal_deinit` takes back, as they read.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Set, members};

use super::{Mac, Priorities};

members! {
    /// A bit of the words `hal_deinit` takes back.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum MacTakenBackBit {
        /// The default priority is enabled.
        DefaultPriority,
        /// `AUX_ENABLE` bit 0, which `hal_deinit` sets.
        StatisticsClear,
        /// `AUX_ENABLE` bit 1, which the cold preparation sets.
        AuxBit1,
        /// The cold handshake asked.
        HandshakeRequest,
        /// The cold handshake answered.
        HandshakeReady,
    }
}

/// The words `hal_deinit` takes back, as they read: what a stop leaves to the
/// block's reset. A probe's observation, which decides nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacTakenBackWords {
    /// The three coexistence priorities `hal_deinit` zeroes.
    pub priorities: Priorities,
    /// The bits of the other two words and the default priority's enable that
    /// read set.
    pub set: Set<MacTakenBackBit>,
}

impl<P: Placement> Mac<P> {
    /// [`MacTakenBackWords`], each word read once.
    pub fn taken_back_words(&self) -> MacTakenBackWords {
        let aux = self.txrx_suffix.read_aux_enable();
        let handshake = self.cold_handshake.read_cold_handshake_control();
        MacTakenBackWords {
            priorities: self.priorities(),
            set: Set::of_present([
                (
                    self.coex_init.read_default_control().default_pti_enable(),
                    MacTakenBackBit::DefaultPriority,
                ),
                (
                    aux.hardware_statistics_clear_pulse(),
                    MacTakenBackBit::StatisticsClear,
                ),
                (aux.bit_1_opaque(), MacTakenBackBit::AuxBit1),
                (handshake.request(), MacTakenBackBit::HandshakeRequest),
                (handshake.ready(), MacTakenBackBit::HandshakeReady),
            ]),
        }
    }
}
