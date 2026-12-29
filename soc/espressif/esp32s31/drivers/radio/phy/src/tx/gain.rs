//! The transmit gains: their base, their adjustment, and the generated table's entries, shared by
//! the whole table's publisher and the stepped one.

use oer_portable_values_bounded::bits::{U8, U16};

/// The base of the generated transmit gains, on the scale of the gain tables' references: what
/// the tracking of the temperature moves.
///
/// **Bluetooth's is always zero here.** Its byte of the vendor's (`phy_param[0x124]`) is 0 in the
/// initial data (BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223). The one store to it that an analysis of
/// the library finds is `phy_txpwr_cal_track_new`'s (+0xc0), in the branch that tracks Bluetooth,
/// which no pass of ours runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GainBase(i8);

impl GainBase {
    pub(crate) const ZERO: Self = Self(0);

    pub(crate) const fn new(base: i8) -> Self {
        Self(base)
    }

    pub(crate) const fn get(self) -> i8 {
        self.0
    }
}

/// What the TX power's calibration found that the generated gains' target lies too high by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GainAdjustment(i8);

impl GainAdjustment {
    pub(crate) const fn new(adjustment: i8) -> Self {
        Self(adjustment)
    }

    pub const fn get(self) -> i8 {
        self.0
    }
}

/// The baseband gain of a table's entry: each has its row of the image's seed, the power
/// detector's row of the same number.
///
/// SOURCE(esp32s31): the middle tables of `phy_wifi_get_tx_tab_new` and `phy_bt_get_tx_tab_new`
/// hold these three alone. The ROM's `phy_txbbgain_to_index` knows two gains more, 0x20 and 0xa0,
/// which neither names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BasebandGain {
    Zero,
    Half,
    Full,
}

impl BasebandGain {
    /// The gain's hardware encoding.
    pub const fn word(self) -> U16<9> {
        match self {
            Self::Zero => U16::constant::<0>(),
            Self::Half => U16::constant::<0x0080>(),
            Self::Full => U16::constant::<0x0100>(),
        }
    }

    /// Its row of `rows`.
    pub(crate) const fn row(self, rows: &SeedRows) -> crate::tx::dc_offset::TransmitDcPoints {
        let [zero, half, full] = *rows;
        match self {
            Self::Zero => zero,
            Self::Half => half,
            Self::Full => full,
        }
    }
}

/// The seed of a gain image: the TX DC codes of the power detector's three rows, by the baseband
/// gain that each was measured at.
pub(crate) type SeedRows = [crate::tx::dc_offset::TransmitDcPoints; 3];

/// A gain table before its publication: its generated gains, in the memory's order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Image<const N: usize> {
    pub(crate) seed: SeedRows,
    pub(crate) gains: [Gain; N],
    /// The transmit IQ correction.
    pub(crate) config: oer_ip_espressif_fe_block::iq_correction::IqCorrection,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Generator {
    pub target: GainReference,
    /// What the calibration's curve has at the channel.
    pub interpolation: crate::tx::power::CurvePoint,
    pub table_index: GainPosition,
}

impl Default for Generator {
    fn default() -> Self {
        Self {
            target: GainReference(0),
            interpolation: crate::tx::power::CurvePoint::ZERO,
            table_index: GainPosition::FIRST,
        }
    }
}

/// A table of the radio's settings, each six bits, checked as it is built.
macro_rules! radio_gains {
    ($($gain:literal),+ $(,)?) => {
        [$(oer_portable_values_bounded::bits::U8::<6>::constant::<$gain>()),+]
    };
}
pub(crate) use radio_gains;

/// A generated gain: an entry of the memory without its seed and its configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Gain {
    /// The radio's setting, the vendor's first table (`gain_72` of the memory's entry).
    pub(crate) radio: U8<6>,
    pub(crate) baseband: BasebandGain,
    /// The digital correction of what the two settings leave (`gain_32`).
    pub(crate) digital: u8,
}

impl Gain {
    /// A place of a table before it is generated.
    pub(crate) const UNSET: Self = Self {
        radio: U8::constant::<0>(),
        baseband: BasebandGain::Zero,
        digital: 0,
    };
}

/// A signed gain reference: what the entries of the vendor's third table and the generator's target
/// are measured in. Its physical unit is not established.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct GainReference(i16);

impl GainReference {
    pub(crate) const fn new(reference: i16) -> Self {
        Self(reference)
    }

    /// A table of the vendor's halfwords, as his object holds them.
    pub(crate) const fn table(halfwords: [i16; 18]) -> [Self; 18] {
        let mut table = [Self(0); 18];
        let mut places: &mut [Self] = &mut table;
        let mut rest: &[i16] = &halfwords;
        while let ([place, more @ ..], [halfword, later @ ..]) = (places, rest) {
            *place = Self(*halfword);
            places = more;
            rest = later;
        }
        table
    }

    /// How far it lies above `other`, by the ROM's 16-bit arithmetic.
    pub(crate) const fn above(self, other: Self) -> i16 {
        self.0.wrapping_sub(other.0)
    }

    /// Moved by `difference`, by the ROM's 16-bit arithmetic.
    pub(crate) const fn moved(self, difference: i16) -> Self {
        Self(self.0.wrapping_add(difference))
    }
}

/// A position in a transmit gain table.
pub(crate) type GainPosition = oer_portable_values_bounded::Index<18>;

/// Walk `table` from `index` to the entry bracketing `target`.
pub(crate) fn select_gain_position(
    table: &[GainReference; 18],
    mut index: GainPosition,
    target: GainReference,
) -> GainPosition {
    let mut iteration = 0;
    while iteration != table.len() {
        if target < index.read(table) {
            let Some(next) = index.next() else {
                break;
            };
            index = next;
            if target >= next.read(table) {
                break;
            }
        } else {
            let Some(previous) = index.previous() else {
                break;
            };
            if target < previous.read(table) {
                break;
            }
            index = previous;
        }
        // At most the table's length: no wrap.
        iteration = iteration.wrapping_add(1);
    }
    index
}
