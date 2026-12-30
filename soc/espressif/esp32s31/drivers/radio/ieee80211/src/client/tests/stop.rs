//! The MAC's release after a quiet, and its halt, over the journal of register
//! accesses, the MAC's activity answered by its model.

use crate::over_journal::running;
use oer_ip_espressif_wifi_mac_block::{
    MAC_STOP_HOLD, receive::WalkerEdge, registers::rx_control::WalkerEnable,
};
use oer_ip_espressif_wifi_mac_model::activity::{BusyFor, MacActivityModel};
use oer_ip_espressif_wifi_mac_model::interrupts::MacInterruptBank;
use oer_portable_machine_mmio::Fence;
use oer_portable_machine_model::{JournalLog, RunDuration, Unmarked, compare_runs};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;

use crate::client::{OpenMac, WifiOn};
use crate::over_journal::{MacParts, with_mac, with_mac_parts};
use oer_portable_machine_model::JournalPlaces;
use oer_soc_espressif_esp32s31_hal::radio::clocks::WifiBusHeld;
use oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth;

type Model = MacActivityModel<MacInterruptBank<FromFacts>>;
type Log = JournalLog<Model, Unmarked>;

/// A hold of `micros` on the run's time, as an expectation writes one.
fn held(log: &Log, micros: u32) {
    use oer_portable_time_contracts_settle::{Settle, SettleLimit, hold};
    let limit = SettleLimit::new(Duration::from_micros(u64::from(micros)));
    hold(Settle::new(limit.expect("a settle's length"), log));
}

/// `run` over the open MAC of a fresh journal.
fn over(log: &mut Log, run: impl for<'l> FnOnce(&mut OpenMac<JournalPlaces<'l, Model, Unmarked>>)) {
    with_mac(&*log, run);
}

/// The MAC's release is its stop request's end, then the link that Wi-Fi runs with.
#[test]
fn a_release_ends_the_request_then_selects_the_link() {
    let make = || {
        MacActivityModel::new(
            regions::wifi_mac::REGION,
            BusyFor::Time(RunDuration::ZERO),
            MacInterruptBank::at_reset(regions::wifi_mac::REGION, FromFacts),
        )
    };
    let parted = compare_runs(
        make,
        |log| over(log, |mac| mac.resume()),
        |log| {
            over(log, |mac| {
                mac.mac.release_stop_without_power_save();
                mac.power
                    .opened(&())
                    .select_wifi_no_power_save_regdma_link();
            });
        },
    );
    assert_eq!(parted, None);
}

/// A halt is the walker's edge, the MAC's timers stopped, the banks closed, the request and its hold, and the block's
/// reset after them: the same as those made one by one. The activity is not
/// read.
#[test]
fn a_halted_mac_s_block_is_reset_after_the_edge_and_the_request() {
    for busy in [BusyFor::Time(RunDuration::ZERO), BusyFor::Ever] {
        let make = || {
            MacActivityModel::new(
                regions::wifi_mac::REGION,
                busy,
                MacInterruptBank::at_reset(regions::wifi_mac::REGION, FromFacts),
            )
        };
        let width = PhyChannelWidth::Mhz20;
        let parted =
            compare_runs(
                make,
                |log| {
                    let log = &*log;
                    with_mac_parts(log, |parts: MacParts<'_, JournalLog<Model, Unmarked>>| {
                        let MacParts {
                            mut radio,
                            access,
                            mut walker,
                            ..
                        } = parts;
                        let edge = WalkerEdge::of_modelled_ring(&mut walker);
                        let before = log.time().now();
                        let halted = running(access).halt(edge, log);
                        assert!(
                            log.time()
                                .now()
                                .saturating_duration_since(before)
                                .as_micros()
                                >= MAC_STOP_HOLD.limit().as_micros(),
                            "the request is held"
                        );
                        let _mac = WifiOn::opened(&mut radio, &()).reset_halted(halted, width);
                    });
                },
                |log| {
                    let log = &*log;
                    with_mac_parts(log, |parts: MacParts<'_, JournalLog<Model, Unmarked>>| {
                        let MacParts {
                            mut radio,
                            mut access,
                            walker,
                            ..
                        } = parts;
                        let mut walker = walker.into_modelled();
                        walker.modify_rx_control(|w| {
                            w.set_walker_enable(WalkerEnable::Disabled);
                        });
                        walker.order(Fence::All);
                        access.power.opened(&()).stop_station_tbtt();
                        access.power.opened(&()).stop_station_tsf();
                        access.power.opened(&()).stop_softap_tsf();
                        access.mac.close_interrupts();
                        access.mac.request_stop_without_power_save();
                        held(log, 20);
                        super::pulse(&radio.clocks.mac_reset(WifiBusHeld::shown::<
                            JournalPlaces<'_, Model, Unmarked>,
                        >(&())));
                        radio.phy.write_back_in_the_mac(
                            width,
                            WifiBusHeld::shown::<JournalPlaces<'_, Model, Unmarked>>(&()),
                        );
                        access.mac.erase_key_table();
                    });
                },
            );
        assert_eq!(parted, None, "{busy:?}");
    }
}
