//! The RX saturation check, `phy_check_rx_sat`, as one plain procedure:
//! eleven PBUS force tests, the vendor's 5 µs, then 100 samples of the
//! estimator's activity indication, PBUS in its debug mode throughout.

use crate::analog::pbus::ForceTest;
use crate::analog::pbus::{PbusPath, PbusPoint, Selector};

pub const PHY_RX_SATURATION_DELAY_MICROS: u32 = 5;
pub const PHY_RX_SATURATION_SAMPLE_COUNT: u8 = 100;

const PHY_RX_SATURATION_PBUS_COUNT: u8 = 11;

const fn pbus_transaction(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x40),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            crate::analog::pbus::RX_PATH as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        6 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        9 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        _ => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
    }
}

/// What the saturation check measured: how many of its
/// [`PHY_RX_SATURATION_SAMPLE_COUNT`] samples found the activity
/// indication set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxSaturation {
    pub saturated_samples: u8,
}

impl PhyRxSaturation {
    /// The check's verdict: any sample with the indication set is a
    /// saturation (the vendor's `phy_param[0x1ae]` set to 1).
    pub const fn verdict(self) -> RxSaturation {
        if self.saturated_samples == 0 {
            RxSaturation::Clear
        } else {
            RxSaturation::Detected
        }
    }
}

/// Whether the registration's saturation check found the receiver
/// saturated: the RX DC searches then admit an estimate whatever its
/// readiness activity. Written by the registration, read by its RX gain
/// and the tracking's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxSaturation {
    /// No sample found the indication set, or no check has run.
    Clear,
    /// At least one sample found it set.
    Detected,
}

const SATURATION_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    match oer_portable_time_contracts_settle::SettleLimit::new(
        oer_portable_time_values::Duration::from_micros(PHY_RX_SATURATION_DELAY_MICROS as u64),
    ) {
        Some(limit) => limit,
        None => panic!("the saturation's settle lies within the longest a settle may wait"),
    };

/// The longest [`rx_saturation`] spins: its eleven force tests, each at
/// its longest, its settle and the work mode's two settles; the samples
/// are reads.
#[cfg(test)]
pub(crate) const RX_SATURATION_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        PHY_RX_SATURATION_PBUS_COUNT as u64 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
            + PHY_RX_SATURATION_DELAY_MICROS as u64
            + crate::analog::pbus::WORK_MODE_BOUND.as_micros(),
    );

/// PBUS in its debug mode, a level run by [`crate::scope::within`]: the
/// debug mode its set-up, the work mode with its pulse its take-down;
/// neither can fail.
struct DebugMode<
    'a,
    K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> {
    counter: &'a K,
    registers: &'a mut R,
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for DebugMode<'_, K, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_soc_espressif_esp32s31_hal::radio::phy::pbus::port(self.registers),
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        // SOURCE: rev0 ROM `phy_pbus_force_mode(0)` at the end of pinned
        // libphy `phy_check_rx_sat` (Blobray `function-records`,
        // `0x2f82413e`..`0x2f824186`): after the work mode it reads
        // `WIFI_BB_CFG & 2` and, set, holds 1 µs, sets bit 23 of
        // `wifi_bb+0x02c`, holds 2 µs and clears it
        // (oer-notes/research/671-the-22-blocks-2026-12-13.md, block 18).
        // The two settles are the take-down's bounded settles.
        crate::analog::pbus::work_mode::<K>(self.counter, self.registers);
        Ok(())
    }
}

/// The RX saturation check, whole: pinned libphy `phy_check_rx_sat`. PBUS
/// in its debug mode ([`DebugMode`]), the eleven force tests, the 5 µs
/// settle, then [`PHY_RX_SATURATION_SAMPLE_COUNT`] samples of the activity
/// indication; the work mode, with its pulse when the Wi-Fi baseband is
/// enabled, is written back on every way out.
///
/// # Errors
///
/// [`crate::fault::PhyFault`]: a force test ran out; the record
/// keeps its command and `site`.
pub(crate) fn rx_saturation<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyRxSaturation, crate::fault::PhyFault> {
    let level = DebugMode::<K, _> { counter, registers };
    crate::scope::within(level, |level| {
        for index in 0..PHY_RX_SATURATION_PBUS_COUNT {
            crate::analog::pbus::force(
                counter,
                level.registers,
                pbus_transaction(index),
                record,
                site,
            )?;
        }
        crate::wait::short_settle(counter, SATURATION_SETTLE);
        let mut saturated_samples = 0_u8;
        for _ in 0..PHY_RX_SATURATION_SAMPLE_COUNT {
            if oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::sample_activity(
                level.registers,
            ) {
                saturated_samples = saturated_samples.wrapping_add(1);
            }
        }
        Ok(PhyRxSaturation { saturated_samples })
    })
}

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < PHY_RX_SATURATION_DELAY_MICROS as u64 {
    panic!("the spun limit holds the saturation's settle");
};
