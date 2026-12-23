//! The PHY's one diagnostic record: the last wait of its hardware that ran
//! out, and how many ran out since the registration began; the last
//! TX DC search that found no vertex, and how many did not; and the first
//! status word of the baseband's watchdog that was not zero.
//!
//! A procedure that waits for its hardware is lent the record beside the
//! registers and writes it where its wait runs out, before it returns its
//! fault; the fault itself names only the hardware's cause
//! ([`crate::fault::PhyFault`]). The record lives in the PHY's state, which
//! rests in its owner's frame, so the owner reads it after an operation
//! failed and the PHY is down. Later areas add their sites and transactions.

use core::num::{NonZeroU16, NonZeroU32};

use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::radio::phy::{i2c::Address, pbus::ForceTest};

/// Where a wait ran out: the procedure, or the parent whose wait it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitSite {
    /// The PBUS clear of the retained wake.
    WakePbusClear,
    /// The PBUS clear of a tracking pass's calibration.
    TrackingPbusClear,
    /// The PBUS clear of the cold RF-init prefix.
    ColdPbusClear,
    /// A force test of the cold calibration (the crystal duty, RX DCO).
    ColdForceTest,
    /// A force test of the RX gain.
    RxGain,
    /// A force test of the RX saturation detector.
    RxSaturation,
    /// A force test, an estimate's ready poll or a field's read or write
    /// of the RX IQ's gain search and its measurements.
    RxIqGain,
    /// A force test of the RX IQ initialization's receive path, or its
    /// TX capacitance byte's write.
    RxIqInit,
    /// A force test of the RX DC offset.
    RxDcOffset,
    /// A force test of the TX calibration's environment around the TX
    /// capacitance.
    TxCapEnvironment,
    /// A force test of the TX calibration's environment around Wi-Fi's TX
    /// power.
    TxPowerEnvironment,
    /// A force test of the TX calibration's environment around the TX IQ.
    TxIqEnvironment,
    /// A force test of the TX calibration's environment around Bluetooth's
    /// TX power.
    BluetoothTxPowerEnvironment,
    /// A force test or the comparators' ready poll of the TX DC offset.
    TxDcOffset,
    /// A force test or the comparators' ready poll of Bluetooth's TX DC
    /// offset.
    BluetoothTxDcOffset,
    /// A force test of the TX DC by the power detector.
    TxDcPowerDetector,
    /// A force test or a conversion of the TX DC power detector's search.
    TxDcPowerDetectorSearch,
    /// A force test of Bluetooth's TX DC by the power detector.
    BluetoothTxDcPowerDetector,
    /// A force test or a conversion of Bluetooth's TX DC power detector's
    /// search.
    BluetoothTxDcPowerDetectorSearch,
    /// A force test or a conversion of the TX IQ.
    TxIq,
    /// A force test or a conversion of the TX power detector.
    TxPowerDetector,
    /// A conversion of the TX capacitance calibration.
    TxCap,
    /// A conversion of the TX power calibration.
    TxPower,
    /// A conversion of Bluetooth's TX power calibration.
    BluetoothTxPowerConversion,
    /// A force test of the Bluetooth TX power.
    BluetoothTxPower,
    /// A bus transaction of the Bluetooth TX power's analog control.
    BluetoothTxPowerControl,
    /// A field write of the RX gain.
    RxGainField,
    /// A field write of tracking.
    TrackingField,
    /// A field write of the TX capacitance calibration.
    TxCapField,
    /// A field write of Wi-Fi's TX power calibration.
    TxPowerField,
    /// Bluetooth's TX capacitance byte, before its TX power.
    BluetoothTxCapField,
    /// A field write of Bluetooth's TX power calibration.
    BluetoothTxPowerField,
    /// A field write of the TX IQ: its loopback's, its D-codes' and its
    /// capacitance byte's.
    TxIqField,
    /// A field write of the TX IQ's loopback in the RX IQ's root.
    RxIqLoopback,
    /// The channel frequency's initialization of the cold RF-init prefix.
    ChannelFrequencyInit,
    /// The crystal duty's frequency of the cold RF-init prefix.
    CrystalDutyFrequency,
    /// The crystal duty of the cold RF-init prefix, but its frequency.
    CrystalDuty,
    /// The Bluetooth TX gain initialization's frequency.
    BluetoothTxGainFrequency,
    /// The RX IQ initialization's frequency.
    RxIqInitFrequency,
    /// The TX IQ initialization's frequency.
    TxIqInitFrequency,
    /// The RX gain's frequency.
    RxGainFrequency,
    /// The TX capacitor calibration's frequencies.
    TxCapFrequency,
    /// The TX power calibration's frequency.
    TxPowerFrequency,
    /// Bluetooth's TX power calibration's frequency.
    BluetoothTxPowerFrequency,
    /// The D-code calibration of the baseband initialization.
    BasebandDcode,
    /// The D-code calibration of a tracking pass.
    TrackingDcode,
    /// The retained wake's clock-generator reset.
    WakeClockGenerator,
    /// The retained wake's frequency I2C publication.
    WakeFrequencyI2c,
    /// The analog supply's opening and its SDM poll of the cold RF-init
    /// prefix.
    ColdOpenI2c,
    /// The analog supply's opening and its SDM poll of the retained wake.
    WakeOpenI2c,
    /// A configuration operation or a read of the cold RF-init prefix.
    ColdI2cConfiguration,
    /// A configuration operation of the retained wake.
    WakeI2cConfiguration,
    /// The retained wake's second I2C initialization stage.
    WakeI2cStageTwo,
    /// The retained wake's reset of the analog I2C master.
    WakeMasterReset,
    /// The retained wake's TX capacitance write.
    WakeTxCap,
    /// The RC calibration of the cold RF-init prefix.
    ColdRcCalibration,
    /// The charge pump calibration of the cold RF-init prefix.
    ColdChargePump,
    /// The baseband initialization's first temperature read.
    BasebandTemperatureFirst,
    /// The baseband initialization's second temperature read.
    BasebandTemperatureSecond,
    /// The registration's temperature read.
    RegistrationTemperature,
    /// The registration's reset of the analog I2C master.
    RegistrationMasterReset,
    /// The registration's last analog-bus read.
    RegistrationFinalI2c,
    /// A channel's temperature read.
    ChannelTemperature,
    /// A channel's frequency step.
    ChannelFrequency,
    /// A channel's TX capacitance write or read.
    ChannelTxCap,
    /// A tracking pass's temperature read.
    TrackingTemperature,
    /// The TX IQ initialization's temperature read.
    TxIqTemperature,
    /// The close's temperature read.
    CloseTemperature,
    /// A bus write of the close (`phy_close_rf`'s RF control and its two
    /// bias registers).
    CloseI2c,
    /// A bus call of a tracking pass's RFPLL capacitor search.
    TrackingRfpll,
    /// The retained wake's synthesizer readiness: its deadline and its
    /// polls.
    WakeFrequencyReady,
}

/// The transaction whose wait ran out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transaction {
    /// A PBUS force test: its command.
    Pbus(ForceTest),
    /// An analog-bus transaction: the byte it stopped at.
    AnalogBus(Address),
    /// The analog master's host stayed busy after its reset pulse: the
    /// host.
    MasterReset(oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Host),
    /// The RFPLL's calibration did not report its lock within its poll;
    /// the procedure went on, as the vendor's does.
    RfpllLock,
    /// The frequency control did not report the selected frequency ready
    /// within its poll.
    FrequencyReady,
    /// The SDM did not show its stable value within its poll after the
    /// analog supply opened; the procedure went on, as the vendor's does.
    SdmStable,
    /// The charge pump's calibration did not report its lock within its
    /// poll; the procedure went on, as the vendor's does.
    ChargePumpLock,
    /// The temperature sensor's DAC, read from the bus, is none of its
    /// table's: the code read.
    TemperatureDac(u8),
    /// The DC/IQ estimator did not report ready within its poll.
    EstimatorReady,
    /// The power detector's SAR did not report a conversion ready within
    /// its poll.
    SarReady,
    /// The TX DC comparators did not report their measurement ready within
    /// their poll.
    TxDcReady,
    /// The wait's deadline is past the timer's range: the wait did not
    /// run its length.
    DeadlineRefused,
}

/// A transaction's kind, without its value: what a test compares where a
/// fault's cause is the record's.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cause {
    Pbus,
    AnalogBus,
    MasterReset,
    RfpllLock,
    FrequencyReady,
    SdmStable,
    ChargePumpLock,
    TemperatureDac,
    EstimatorReady,
    SarReady,
    TxDcReady,
    DeadlineRefused,
}

#[cfg(test)]
impl Transaction {
    /// The transaction's kind.
    pub(crate) const fn cause(self) -> Cause {
        match self {
            Self::Pbus(_) => Cause::Pbus,
            Self::AnalogBus(_) => Cause::AnalogBus,
            Self::MasterReset(_) => Cause::MasterReset,
            Self::RfpllLock => Cause::RfpllLock,
            Self::FrequencyReady => Cause::FrequencyReady,
            Self::SdmStable => Cause::SdmStable,
            Self::ChargePumpLock => Cause::ChargePumpLock,
            Self::TemperatureDac(_) => Cause::TemperatureDac,
            Self::EstimatorReady => Cause::EstimatorReady,
            Self::SarReady => Cause::SarReady,
            Self::TxDcReady => Cause::TxDcReady,
            Self::DeadlineRefused => Cause::DeadlineRefused,
        }
    }
}

/// A wait that ran out: its site and its transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExhaustedWait {
    pub site: WaitSite,
    pub transaction: Transaction,
}

/// The waits of the record: none ran out, or the last that did and how
/// many did, the count saturating.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Waits {
    /// No wait ran out since the registration began.
    Clean,
    /// At least one did.
    Exhausted {
        last: ExhaustedWait,
        count: NonZeroU16,
    },
}

/// A TX DC search through the power detector that found no vertex within
/// its points ([`crate::tx::dc_parabola`]): its row, its component (0, 1),
/// the fits it took and the code it kept, its least reading's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MissedVertex {
    pub row: u8,
    pub component: u8,
    pub fits: u8,
    pub code: u16,
}

/// The searches of the record: every one found its vertex, or the last
/// that did not and how many did not, the count saturating.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Vertices {
    /// Every search since the registration began found its vertex.
    Found,
    /// At least one did not.
    Missed {
        last: MissedVertex,
        count: NonZeroU16,
    },
}

/// The RX DC calibrations of the record: every search of every one
/// converged, or the last calibration with a search that reached its
/// iteration limit and how many calibrations had one, the count
/// saturating (the vendor's guard, a search that does not
/// converge, kept where it is seen).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxDcSearches {
    /// Every RX DC search since the registration began converged.
    Converged,
    /// At least one calibration had a search that did not.
    Limited {
        last: crate::rx::gain_calibration::PhyRxGainDcQuality,
        count: NonZeroU16,
    },
}

/// The baseband's own watchdog, by its status word. The registration arms it
/// (`phy_bb_wdg_cfg`), and it resets the baseband by itself: the PHY's words
/// would be gone with no fault of any procedure. What the word's bits mean is
/// not known, so the record keeps the word and says no more; nothing is
/// decided by it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BasebandWatchdog {
    /// Every reading since the registration began was zero.
    Silent,
    /// One was not: the first such word, and when it was read.
    Told { first: NonZeroU32, at: Instant },
}

/// The record: its waits, its vertex searches, its RX DC searches and the
/// baseband's watchdog, four facts apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRecord {
    waits: Waits,
    vertices: Vertices,
    rx_dc: RxDcSearches,
    watchdog: BasebandWatchdog,
}

impl PhyRecord {
    /// No wait ran out, every search found its vertex and the baseband's
    /// watchdog told nothing.
    pub const CLEAN: Self = Self {
        waits: Waits::Clean,
        vertices: Vertices::Found,
        rx_dc: RxDcSearches::Converged,
        watchdog: BasebandWatchdog::Silent,
    };

    /// The waits that ran out, saturating.
    pub const fn count(&self) -> u16 {
        match self.waits {
            Waits::Clean => 0,
            Waits::Exhausted { count, .. } => count.get(),
        }
    }

    /// The last wait that ran out, if one did.
    pub const fn last(&self) -> Option<ExhaustedWait> {
        match self.waits {
            Waits::Clean => None,
            Waits::Exhausted { last, .. } => Some(last),
        }
    }

    /// The last wait that ran out, as a test compares it: its site and its
    /// transaction's kind.
    #[cfg(test)]
    pub(crate) const fn last_cause(&self) -> Option<(WaitSite, Cause)> {
        match self.last() {
            Some(wait) => Some((wait.site, wait.transaction.cause())),
            None => None,
        }
    }

    /// The waits, as a sum.
    pub const fn waits(&self) -> Waits {
        self.waits
    }

    /// The searches, as a sum.
    pub const fn vertices(&self) -> Vertices {
        self.vertices
    }

    /// Record that the wait of `transaction` at `site` ran out.
    pub(crate) fn exhausted(&mut self, site: WaitSite, transaction: Transaction) {
        let last = ExhaustedWait { site, transaction };
        self.waits = Waits::Exhausted {
            last,
            count: match self.waits {
                Waits::Clean => NonZeroU16::MIN,
                Waits::Exhausted { count, .. } => count.saturating_add(1),
            },
        };
    }

    /// The RX DC calibrations, as a sum.
    pub const fn rx_dc(&self) -> RxDcSearches {
        self.rx_dc
    }

    /// Record an RX DC calibration's convergence: kept when a search
    /// reached its iteration limit.
    pub(crate) fn rx_dc_calibrated(
        &mut self,
        quality: crate::rx::gain_calibration::PhyRxGainDcQuality,
    ) {
        if quality.all_converged() {
            return;
        }
        self.rx_dc = RxDcSearches::Limited {
            last: quality,
            count: match self.rx_dc {
                RxDcSearches::Converged => NonZeroU16::MIN,
                RxDcSearches::Limited { count, .. } => count.saturating_add(1),
            },
        };
    }

    /// The baseband's watchdog, as a sum.
    pub const fn watchdog(&self) -> BasebandWatchdog {
        self.watchdog
    }

    /// Record the baseband watchdog's status `word`, read `at`: the first that
    /// is not zero is kept.
    pub(crate) fn watchdog_read(&mut self, word: u32, at: Instant) {
        if let (BasebandWatchdog::Silent, Some(first)) = (self.watchdog, NonZeroU32::new(word)) {
            self.watchdog = BasebandWatchdog::Told { first, at };
        }
    }

    /// Record that a search found no vertex.
    pub(crate) fn missed_vertex(&mut self, last: MissedVertex) {
        self.vertices = Vertices::Missed {
            last,
            count: match self.vertices {
                Vertices::Found => NonZeroU16::MIN,
                Vertices::Missed { count, .. } => count.saturating_add(1),
            },
        };
    }
}

#[cfg(test)]
mod tests {
    use oer_soc_espressif_esp32s31_hal::radio::phy::pbus::{
        ForceTest, PbusPath, PbusPoint, Selector,
    };

    use core::num::{NonZeroU16, NonZeroU32};

    use oer_portable_time_values::Instant;

    use super::{
        BasebandWatchdog, MissedVertex, PhyRecord, RxDcSearches, Transaction, Vertices, WaitSite,
        Waits,
    };

    const COMMAND: ForceTest = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0);

    #[test]
    fn the_record_keeps_the_last_exhausted_wait_and_a_saturating_count() {
        let mut record = PhyRecord::CLEAN;
        assert_eq!((record.count(), record.last()), (0, None));
        record.exhausted(WaitSite::WakePbusClear, Transaction::Pbus(COMMAND));
        record.exhausted(WaitSite::RxGain, Transaction::Pbus(COMMAND));
        assert_eq!(record.count(), 2);
        assert_eq!(record.last().map(|last| last.site), Some(WaitSite::RxGain));
        for _ in 0..u32::from(u16::MAX) {
            record.exhausted(WaitSite::TxIq, Transaction::Pbus(COMMAND));
        }
        assert_eq!(record.count(), u16::MAX);
        assert_eq!(record.last().map(|last| last.site), Some(WaitSite::TxIq));
    }

    /// A calibration whose every search converged leaves the record as it
    /// was; one with a search at its limit is kept, the last of them with
    /// the count, apart from the waits and the vertices.
    #[test]
    fn an_rx_dc_calibration_is_kept_only_when_a_search_reached_its_limit() {
        use crate::rx::gain_calibration::{FINE_CODES, PhyRxGainDcQuality};
        let mut converged = PhyRxGainDcQuality::EMPTY;
        for gain in oer_portable_values_bounded::Index::<11>::every() {
            converged.record_shared(gain, crate::rx::gain_calibration::Convergence::Converged);
        }
        for gain in oer_portable_values_bounded::Index::<8>::every() {
            converged
                .record_wifi_baseband(gain, crate::rx::gain_calibration::Convergence::Converged);
        }
        for fine in oer_portable_values_bounded::Index::<FINE_CODES>::every() {
            converged.record_wifi_fine(fine, crate::rx::gain_calibration::Convergence::Converged);
        }
        assert!(converged.all_converged());
        let mut one_limited = converged;
        one_limited.record_wifi_fine(
            oer_portable_values_bounded::Index::constant::<2>(),
            crate::rx::gain_calibration::Convergence::Limited,
        );

        let mut record = PhyRecord::CLEAN;
        record.rx_dc_calibrated(converged);
        assert_eq!(record, PhyRecord::CLEAN);
        record.rx_dc_calibrated(PhyRxGainDcQuality::EMPTY);
        record.rx_dc_calibrated(converged);
        record.rx_dc_calibrated(one_limited);
        assert_eq!(
            record.rx_dc(),
            RxDcSearches::Limited {
                last: one_limited,
                count: NonZeroU16::new(2).expect("two"),
            }
        );
        assert_eq!(
            (record.waits(), record.vertices()),
            (Waits::Clean, Vertices::Found)
        );
        for _ in 0..u32::from(u16::MAX) {
            record.rx_dc_calibrated(one_limited);
        }
        assert!(matches!(
            record.rx_dc(),
            RxDcSearches::Limited { count, .. } if count.get() == u16::MAX
        ));
    }

    #[test]
    fn the_watchdog_s_first_word_is_kept_with_its_time_and_a_zero_is_none() {
        let mut record = PhyRecord::CLEAN;
        record.watchdog_read(0, Instant::from_micros(1));
        assert_eq!(record, PhyRecord::CLEAN);
        record.watchdog_read(0x10, Instant::from_micros(2));
        record.watchdog_read(0, Instant::from_micros(3));
        record.watchdog_read(0x20, Instant::from_micros(4));
        assert_eq!(
            record.watchdog(),
            BasebandWatchdog::Told {
                first: NonZeroU32::new(0x10).expect("not zero"),
                at: Instant::from_micros(2),
            }
        );
        assert_eq!(record.waits(), Waits::Clean);
    }

    #[test]
    fn a_missed_vertex_is_kept_apart_from_the_waits() {
        let mut record = PhyRecord::CLEAN;
        let first = MissedVertex {
            row: 1,
            component: 0,
            fits: 1,
            code: 256,
        };
        record.missed_vertex(first);
        assert_eq!((record.waits(), record.count()), (Waits::Clean, 0));
        record.exhausted(WaitSite::TxIq, Transaction::Pbus(COMMAND));
        let second = MissedVertex {
            row: 2,
            component: 1,
            fits: 6,
            code: 316,
        };
        record.missed_vertex(second);
        assert_eq!(record.count(), 1);
        assert_eq!(
            record.vertices(),
            Vertices::Missed {
                last: second,
                count: core::num::NonZeroU16::new(2).unwrap(),
            }
        );
        assert_ne!(record, PhyRecord::CLEAN);
    }
}
