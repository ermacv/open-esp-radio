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

    use oer_chips_esp32s31_pac::tsens::ctrl::PowerUp;
    use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

    use super::super::{model::SensorOutput, model::TemperatureSensor, ops, read_code};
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
    fn the_sensor_answers_its_code_over_the_control_word_as_written() {
        let mut log = JournalLog::new(devices(SensorOutput::Code(0xa5)));
        let word = on_journal(&mut log, |hardware| {
            ops::set_power(&mut phy_blocks_mut(hardware).lp_tsens, PowerUp::Enabled);
            phy_blocks(hardware).lp_tsens.read_ctrl()
        });
        assert_eq!((word.out(), word.power_up()), (0xa5, PowerUp::Enabled));
        // Unscripted, the output reads as written: nothing wrote it.
        let mut log = JournalLog::new(devices(SensorOutput::AsWritten));
        let word = on_journal(&mut log, |hardware| {
            ops::set_power(&mut phy_blocks_mut(hardware).lp_tsens, PowerUp::Enabled);
            phy_blocks(hardware).lp_tsens.read_ctrl()
        });
        assert_eq!((word.out(), word.power_up()), (0, PowerUp::Enabled));
    }
}
