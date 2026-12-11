//! The PHY's one diagnostic record: the last wait of its hardware that ran
//! out, and how many ran out since the registration began.
//!
//! A procedure that waits for its hardware is lent the record beside the
//! registers and writes it where its wait runs out, before it returns its
//! fault; the fault itself names only the hardware's cause
//! ([`crate::fault::PhyFault`]). The record lives in the PHY's state, which
//! rests in its owner's frame, so the owner reads it after an operation
//! failed and the PHY is down. Later areas add their sites and transactions.

use core::num::NonZeroU16;

use oer_chips_esp32s31_hal::radio::phy::{i2c::Address, pbus::ForceTest};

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
    /// A force test of the TX calibration's environment.
    TxCalibrationEnvironment,
    /// A force test or the comparators' ready poll of the TX DC offset.
    TxDcOffset,
    /// A force test of the TX DC by the power detector.
    TxDcPowerDetector,
    /// A force test or a conversion of the TX DC power detector's search.
    TxDcPowerDetectorSearch,
    /// A force test or a conversion of the TX IQ.
    TxIq,
    /// A force test or a conversion of the TX power detector.
    TxPowerDetector,
    /// A conversion of the TX capacitance calibration.
    TxCap,
    /// A conversion of the TX power calibration.
    TxPower,
    /// A force test of the Bluetooth TX power.
    BluetoothTxPower,
    /// A field write of the RX gain.
    RxGainField,
    /// A field write of tracking.
    TrackingField,
    /// A field write of the TX calibration.
    TxCalibrationField,
    /// A field write of the TX IQ: its loopback's (in the RX IQ's root
    /// too), its D-codes' and its capacitance byte's.
    TxIqField,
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
    /// A bus call of a tracking pass's RFPLL capacitor search.
    TrackingRfpll,
}

/// The transaction whose wait ran out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transaction {
    /// A PBUS force test: its command.
    Pbus(ForceTest),
    /// An analog-bus transaction: the byte it stopped at.
    AnalogBus(Address),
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
}

/// A wait that ran out: its site and its transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExhaustedWait {
    pub site: WaitSite,
    pub transaction: Transaction,
}

/// The record: no wait ran out, or the last that did and how many did,
/// the count saturating.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRecord {
    /// No wait ran out since the registration began.
    Clean,
    /// At least one did.
    Exhausted {
        last: ExhaustedWait,
        count: NonZeroU16,
    },
}

impl PhyRecord {
    /// The waits that ran out, saturating.
    pub const fn count(&self) -> u16 {
        match self {
            Self::Clean => 0,
            Self::Exhausted { count, .. } => count.get(),
        }
    }

    /// The last wait that ran out, if one did.
    pub const fn last(&self) -> Option<ExhaustedWait> {
        match self {
            Self::Clean => None,
            Self::Exhausted { last, .. } => Some(*last),
        }
    }

    /// Record that the wait of `transaction` at `site` ran out.
    pub(crate) fn exhausted(&mut self, site: WaitSite, transaction: Transaction) {
        let last = ExhaustedWait { site, transaction };
        *self = Self::Exhausted {
            last,
            count: match self {
                Self::Clean => NonZeroU16::MIN,
                Self::Exhausted { count, .. } => count.saturating_add(1),
            },
        };
    }
}

#[cfg(test)]
mod tests {
    use oer_chips_esp32s31_hal::radio::phy::pbus::{ForceTest, PbusPath, PbusPoint, Selector};

    use super::{PhyRecord, Transaction, WaitSite};

    const COMMAND: ForceTest = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0);

    #[test]
    fn the_record_keeps_the_last_exhausted_wait_and_a_saturating_count() {
        let mut record = PhyRecord::Clean;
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
}
