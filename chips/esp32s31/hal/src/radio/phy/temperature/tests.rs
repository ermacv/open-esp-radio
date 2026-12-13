use super::*;
use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;
use std::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Edge {
    ColdReadout,
    SarResetReleased(bool),
    SarPower(bool),
    SensorClock(bool),
    SensorReset(bool),
    SensorPower(bool),
}

struct Port<'a> {
    clock: &'a VirtualClock<4>,
    edges: Vec<(Instant, Edge)>,
}

impl<'a> Port<'a> {
    fn new(clock: &'a VirtualClock<4>) -> Self {
        Self {
            clock,
            edges: Vec::new(),
        }
    }
    fn record(&mut self, edge: Edge) {
        self.edges.push((self.clock.now(), edge));
    }
}

impl TemperaturePort for Port<'_> {
    fn cold_readout_prefix(&mut self) {
        self.record(Edge::ColdReadout);
    }
    fn hold_sar_reset(&mut self) {
        self.record(Edge::SarResetReleased(false));
    }
    fn release_sar_reset(&mut self) {
        self.record(Edge::SarResetReleased(true));
    }
    fn power_on_sar(&mut self) {
        self.record(Edge::SarPower(true));
    }
    fn power_off_sar(&mut self) {
        self.record(Edge::SarPower(false));
    }
    fn sensor_clock(&mut self, clock: LpTsensClkEn) {
        self.record(Edge::SensorClock(clock == LpTsensClkEn::Enabled));
    }
    fn sensor_reset(&mut self, reset: oer_chips_esp32s31_pac::dictionaries::Reset) {
        self.record(Edge::SensorReset(
            reset == oer_chips_esp32s31_pac::dictionaries::Reset::Asserted,
        ));
    }
    fn sensor_power(&mut self, power: PowerUp) {
        self.record(Edge::SensorPower(power == PowerUp::Enabled));
    }
}

fn settle(clock: &VirtualClock<4>) {
    clock
        .advance(Duration::from_micros(u64::from(
            SAR_I2C_RESET_SETTLE.micros(),
        )))
        .expect("test reset settle fits virtual time");
}

fn expected_acquire(start: Instant) -> Vec<(Instant, Edge)> {
    let ready = start.saturating_add(Duration::from_micros(1));
    std::vec![
        (start, Edge::SarResetReleased(false)),
        (ready, Edge::SarPower(true)),
        (ready, Edge::SarResetReleased(true)),
        (ready, Edge::SensorClock(true)),
        (ready, Edge::SensorReset(true)),
        (ready, Edge::SensorReset(false)),
        (ready, Edge::SensorPower(true)),
    ]
}

#[test]
fn cold_prefix_precedes_the_linked_override_resource_acquire() {
    let clock = VirtualClock::new();
    let mut port = Port::new(&clock);
    let mut resources = Restore::TemperatureIdle;
    let start = clock.now();
    assert_eq!(
        resources.acquire_with(&mut port, || settle(&clock), Acquisition::Cold),
        Ok(())
    );
    let mut expected = std::vec![(start, Edge::ColdReadout)];
    expected.extend(expected_acquire(start));
    assert_eq!(port.edges, expected);
    assert!(!matches!(resources, Restore::TemperatureIdle));
}

#[test]
fn close_releases_sensor_then_clock_then_the_last_sar_i2c_reference() {
    let clock = VirtualClock::new();
    let mut port = Port::new(&clock);
    let mut resources = Restore::TemperatureIdle;
    resources
        .acquire_with(&mut port, || settle(&clock), Acquisition::Warm)
        .expect("first acquire");
    port.edges.clear();
    let close = clock.now();
    resources.release_with(&mut port);
    assert_eq!(
        port.edges,
        [
            (close, Edge::SensorPower(false)),
            (close, Edge::SensorClock(false)),
            (close, Edge::SarPower(false)),
        ]
    );
    assert!(matches!(resources, Restore::TemperatureIdle));
}

#[test]
fn wake_reacquires_in_source_order_after_the_full_named_reset_settle() {
    let clock = VirtualClock::new();
    let mut port = Port::new(&clock);
    let mut resources = Restore::TemperatureIdle;
    resources
        .acquire_with(&mut port, || settle(&clock), Acquisition::Cold)
        .expect("cold acquire");
    resources.release_with(&mut port);
    port.edges.clear();
    let start = clock.now();
    resources
        .acquire_with(&mut port, || settle(&clock), Acquisition::Warm)
        .expect("RF wake");
    assert_eq!(port.edges, expected_acquire(start));
}

#[test]
fn repeated_close_and_wake_cycles_do_not_retain_an_unreleased_power_reference() {
    let clock = VirtualClock::new();
    let mut port = Port::new(&clock);
    let mut resources = Restore::TemperatureIdle;
    for _ in 0..3 {
        let start = clock.now();
        resources
            .acquire_with(&mut port, || settle(&clock), Acquisition::Warm)
            .expect("cycle acquire");
        resources.release_with(&mut port);
        let mut expected = expected_acquire(start);
        expected.extend([
            (clock.now(), Edge::SensorPower(false)),
            (clock.now(), Edge::SensorClock(false)),
            (clock.now(), Edge::SarPower(false)),
        ]);
        assert_eq!(port.edges, expected);
        assert!(matches!(resources, Restore::TemperatureIdle));
        port.edges.clear();
    }
}

#[test]
fn duplicate_acquire_and_unowned_release_do_not_write_hardware() {
    let clock = VirtualClock::new();
    let mut port = Port::new(&clock);
    let mut resources = Restore::TemperatureIdle;
    resources.release_with(&mut port);
    assert!(port.edges.is_empty());
    assert!(matches!(resources, Restore::TemperatureIdle));
    resources
        .acquire_with(&mut port, || settle(&clock), Acquisition::Warm)
        .expect("acquire");
    port.edges.clear();
    let now = clock.now();
    assert_eq!(
        resources.acquire_with(&mut port, || (), Acquisition::Cold),
        Err(TemperaturePowerError::AlreadyAcquired)
    );
    assert!(port.edges.is_empty());
    assert_eq!(clock.now(), now);
}

#[test]
fn the_temperature_resources_are_held_until_released() {
    let clock = VirtualClock::new();
    let mut port = Port::new(&clock);
    let mut route = crate::radio::phy::restore::PhyRouteState::for_host_test();
    route
        .resources_mut()
        .acquire_with(&mut port, || settle(&clock), Acquisition::Warm)
        .expect("acquire");
    assert!(matches!(route.resources_mut(), Restore::Empty));
    route.resources_mut().release_with(&mut port);
    assert!(matches!(route.resources_mut(), Restore::TemperatureIdle));
}

#[test]
fn a_pending_calibration_cannot_lose_its_resource_or_saved_restore_fields() {
    let clock = VirtualClock::new();
    let mut port = Port::new(&clock);
    let mut route = crate::radio::phy::restore::PhyRouteState::for_host_test();
    route
        .resources_mut()
        .acquire_with(&mut port, || settle(&clock), Acquisition::Warm)
        .expect("acquire");
    let fields = crate::radio::phy::baseband::TxDcPwdetFields::default();
    route
        .prepare_txdc_with(&mut (), |()| fields, |()| ())
        .expect("prepare");
    port.edges.clear();
    route.resources_mut().release_with(&mut port);
    assert_eq!(
        route
            .resources_mut()
            .acquire_with(&mut port, || (), Acquisition::Warm),
        Err(TemperaturePowerError::AlreadyAcquired)
    );
    assert!(matches!(
        route.resources_mut(),
        Restore::TxDcPwdet(saved) if *saved == fields
    ));
    assert!(port.edges.is_empty());
    route
        .restore_txdc_with(|saved| assert_eq!(saved, fields))
        .expect("restore");
    assert!(matches!(route.resources_mut(), Restore::Empty));
    route.resources_mut().release_with(&mut port);
    assert!(matches!(route.resources_mut(), Restore::TemperatureIdle));
}

#[test]
fn idle_resources_reject_calibration_before_capturing_fields() {
    use crate::radio::phy::restore::{
        BluetoothTxPowerControlPrepareError, PhyRouteState, TxDcPwdetPrepareError,
    };
    let clock = VirtualClock::new();
    let port = Port::new(&clock);
    let mut route = PhyRouteState::for_host_test();
    {
        let before = port.edges.clone();
        assert_eq!(
            route.prepare_txdc_with(
                &mut (),
                |_| panic!("unavailable owner must not capture"),
                |_| panic!("unavailable owner must not write")
            ),
            Err(TxDcPwdetPrepareError::TemperatureUnavailable)
        );
        assert_eq!(
            route.prepare_bluetooth_tx_power_control(),
            Err(BluetoothTxPowerControlPrepareError::TemperatureUnavailable)
        );
        assert_eq!(port.edges, before);
    }
}

mod on_the_journal {
    //! The temperature operations on the journal of register accesses,
    //! over the sensor's model.

    use oer_chips_esp32s31_pac::tsens::{self, ctrl::PowerUp};
    use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

    use oer_chips_esp32s31_pac::{dictionaries::Reset, lp_peri_clkrst::tsens_ctrl::LpTsensClkEn};

    use super::super::{TemperaturePowerError, acquire, initialize, ops, read_code, release};
    use crate::radio::phy::devices::{SensorCode, SensorOutput, TemperatureSensor, code_of};
    use crate::{
        phy_blocks, phy_blocks_mut,
        radio::{
            domain::PhyHardware,
            phy::{
                devices::{PbusScript, PhyDevices, WifiBaseband},
                registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
            },
        },
    };
    use oer_tools_test_journal::Entry;
    use std::vec::Vec;

    type Devices = PhyDevices<AsWritten>;
    type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>>;

    /// The models with the sensor's output as `output` says.
    fn devices(output: SensorOutput) -> Devices {
        let mut devices = PhyDevices::new(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AsWritten,
        );
        devices.temperature = TemperatureSensor::new(output);
        devices
    }

    fn on_journal<R>(
        log: &mut JournalLog<Devices>,
        run: impl FnOnce(&mut Hardware<'_, '_>) -> R,
    ) -> R {
        let memories = RadioMemories::new(log, 0);
        with_hardware(&*log, memories, run).expect("each memory holds its block's window")
    }

    #[test]
    fn the_code_is_the_sensor_s_output_read_once() {
        for code in [0, 0x5a, 0xff] {
            let mut log = JournalLog::new(devices(SensorOutput::Code(code)));
            assert_eq!(on_journal(&mut log, |hardware| read_code(hardware)), code);
            let difference = compare_runs(
                || devices(SensorOutput::Code(code)),
                |log| {
                    on_journal(log, |hardware| {
                        read_code(hardware);
                    })
                },
                |log| {
                    on_journal(log, |hardware| {
                        phy_blocks(hardware).lp_tsens.read_ctrl();
                    })
                },
            );
            assert_eq!(difference, None, "{code}");
        }
    }

    #[test]
    fn the_code_a_read_found_is_read_from_its_access_alone() {
        for code in [0, 0x5a, 0xff] {
            let mut log = JournalLog::new(devices(SensorOutput::Code(code)));
            on_journal(&mut log, |hardware| {
                read_code(hardware);
                // A write of the control word is no read of a code.
                phy_blocks_mut(hardware).lp_tsens.modify_ctrl(|w| {
                    w.set_power_up(PowerUp::Enabled);
                });
            });
            let found: Vec<SensorCode> = log
                .entries()
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Access(access) => code_of(access),
                    Entry::Mark(_) => None,
                })
                .collect();
            // The read of the code, and the modify's read: each found the
            // code; the write found none.
            assert_eq!(
                found.iter().map(|one| one.get()).collect::<Vec<_>>(),
                [code, code],
                "{code}"
            );
        }
    }

    /// The control word and the clock word after the sensor's power and its
    /// clock are enabled, the sensor's output as `output` says.
    fn sensor_words(output: SensorOutput) -> (tsens::ctrl::R, tsens::clk_conf::R) {
        let mut log = JournalLog::new(devices(output));
        on_journal(&mut log, |hardware| {
            let sensor = &mut phy_blocks_mut(hardware).lp_tsens;
            ops::set_power(sensor, PowerUp::Enabled);
            sensor.modify_clk_conf(|w| {
                w.set_clk_en();
            });
            let sensor = &phy_blocks(hardware).lp_tsens;
            (sensor.read_ctrl(), sensor.read_clk_conf())
        })
    }

    #[test]
    fn the_sensor_answers_its_code_over_the_control_word_as_written() {
        let (word, clock) = sensor_words(SensorOutput::Code(0xa5));
        let (written, written_clock) = sensor_words(SensorOutput::AsWritten);
        // Unscripted, the output reads as written: nothing wrote it.
        assert_eq!(written.out(), 0);
        // Scripted, the output is the code, every other field as written.
        assert_eq!(word.out(), 0xa5);
        assert_eq!(
            (
                word.power_up(),
                word.ready(),
                word.sample_en(),
                word.wakeup_mask()
            ),
            (
                written.power_up(),
                written.ready(),
                written.sample_en(),
                written.wakeup_mask()
            )
        );
        assert_eq!(word.power_up(), PowerUp::Enabled);
        // The block's other words read as written.
        assert_eq!(clock, written_clock);
    }

    /// The sensor's acquisition after its SAR-I2C reset's settle, as the
    /// PAC's accessors write it: the SAR-I2C's reset held, its power, the
    /// reset released, then the sensor's clock, reset pulse and power.
    fn acquired(hardware: &mut Hardware<'_, '_>) {
        let blocks = phy_blocks_mut(hardware);
        blocks.pmu_radio.modify_ana_peri_pwr_ctrl(|w| {
            w.clear_rstb_perif_i2c();
        });
        blocks.pmu_radio.modify_ana_peri_pwr_ctrl(|w| {
            w.set_xpd_perif_i2c();
        });
        blocks.pmu_radio.modify_ana_peri_pwr_ctrl(|w| {
            w.set_rstb_perif_i2c();
        });
        blocks.lp_periclkrst.modify_tsens_ctrl(|w| {
            w.set_lp_tsens_clk_en(LpTsensClkEn::Enabled);
        });
        blocks.lp_periclkrst.modify_tsens_ctrl(|w| {
            w.set_lp_tsens_rst_en(Reset::Asserted);
        });
        blocks.lp_periclkrst.modify_tsens_ctrl(|w| {
            w.set_lp_tsens_rst_en(Reset::Released);
        });
        blocks.lp_tsens.modify_ctrl(|w| {
            w.set_power_up(PowerUp::Enabled);
        });
    }

    /// The sensor's release, as the PAC's accessors write it.
    fn released(hardware: &mut Hardware<'_, '_>) {
        let blocks = phy_blocks_mut(hardware);
        blocks.lp_tsens.modify_ctrl(|w| {
            w.set_power_up(PowerUp::Disabled);
        });
        blocks.lp_periclkrst.modify_tsens_ctrl(|w| {
            w.set_lp_tsens_clk_en(LpTsensClkEn::Disabled);
        });
        blocks.pmu_radio.modify_ana_peri_pwr_ctrl(|w| {
            w.clear_xpd_perif_i2c();
        });
    }

    fn same_accesses(
        operation: impl FnOnce(&mut Hardware<'_, '_>),
        expected: impl FnOnce(&mut Hardware<'_, '_>),
    ) {
        let difference = compare_runs(
            || devices(SensorOutput::AsWritten),
            |log| on_journal(log, operation),
            |log| on_journal(log, expected),
        );
        assert_eq!(difference, None);
    }

    #[test]
    fn the_cold_acquisition_opens_the_readout_path_then_acquires_and_a_second_is_refused() {
        same_accesses(
            |hardware| {
                let mut settled = false;
                assert_eq!(initialize(hardware, || settled = true), Ok(()));
                assert!(settled);
                // A second acquisition is refused, and writes nothing.
                assert_eq!(
                    initialize(hardware, || panic!("a refused acquisition does not settle")),
                    Err(TemperaturePowerError::AlreadyAcquired)
                );
                assert_eq!(
                    acquire(hardware, || panic!("a refused acquisition does not settle")),
                    Err(TemperaturePowerError::AlreadyAcquired)
                );
            },
            |hardware| {
                let blocks = phy_blocks_mut(hardware);
                blocks.lp_tsens.modify_clk_conf(|w| {
                    w.set_clk_en();
                });
                blocks.lp_periclkrst.modify_tsens_ctrl(|w| {
                    w.set_lp_tsens_clk_en(LpTsensClkEn::Enabled);
                });
                blocks.lp_tsens.modify_clk_conf(|w| {
                    w.set_bit_23_opaque();
                });
                blocks.lp_tsens.modify_clk_conf(|w| {
                    w.set_bit_9_opaque();
                });
                acquired(hardware);
            },
        );
    }

    #[test]
    fn a_release_takes_the_sensor_down_and_a_warm_acquisition_brings_it_up_again() {
        same_accesses(
            |hardware| {
                assert_eq!(initialize(hardware, || {}), Ok(()));
                release(hardware);
                // Released, a second release writes nothing.
                release(hardware);
                let mut settled = false;
                assert_eq!(acquire(hardware, || settled = true), Ok(()));
                assert!(settled);
                release(hardware);
            },
            |hardware| {
                let blocks = phy_blocks_mut(hardware);
                blocks.lp_tsens.modify_clk_conf(|w| {
                    w.set_clk_en();
                });
                blocks.lp_periclkrst.modify_tsens_ctrl(|w| {
                    w.set_lp_tsens_clk_en(LpTsensClkEn::Enabled);
                });
                blocks.lp_tsens.modify_clk_conf(|w| {
                    w.set_bit_23_opaque();
                });
                blocks.lp_tsens.modify_clk_conf(|w| {
                    w.set_bit_9_opaque();
                });
                acquired(hardware);
                released(hardware);
                acquired(hardware);
                released(hardware);
            },
        );
    }
}
