use std::{cell::RefCell, rc::Rc, vec::Vec};

use super::*;
use crate::power::clock::ModemClockModule;

type ModemClocks = oer_chips_family_radio_modem_clock::ModemClocks<super::super::Module, ()>;
use crate::power::test_gates::{GateEvent, RecordingGates};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    PreparePowerState,
    WithdrawPowerState,
    Device(ModemClockDevice, bool),
    AcquirePll,
    ReleasePll,
    AcquireAnalogI2c,
    ReleaseAnalogI2c,
    Acquire(PlatformClock),
    Release(PlatformClock),
}

/// One ordered log shared by the modem port and the platform gates.
type Log = Rc<RefCell<Vec<Operation>>>;

struct Port(Log);

impl crate::power::platform::I2cMasterSource for Port {
    fn i2c_master_source(
        &self,
    ) -> oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m {
        oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m::Default
    }
    fn set_i2c_master_source(
        &mut self,
        _source: oer_chips_esp32s31_pac::modem_syscon::clk_conf::ClkI2cMstSel160m,
    ) {
    }
}

impl ModemClockPort for Port {
    type PowerState = ();
    fn publish_power_state(&mut self) {
        self.0.borrow_mut().push(Operation::PreparePowerState);
    }
    fn withdraw_power_state(&mut self, (): ()) {
        self.0.borrow_mut().push(Operation::WithdrawPowerState);
    }
    fn enable_device(&mut self, device: ModemClockDevice) {
        self.0.borrow_mut().push(Operation::Device(device, true));
    }
    fn disable_device(&mut self, device: ModemClockDevice) {
        self.0.borrow_mut().push(Operation::Device(device, false));
    }
}

fn setup() -> (Log, Port, RecordingGates) {
    let log = Log::default();
    let sink = log.clone();
    let platform = RecordingGates::logging(move |event| {
        sink.borrow_mut().push(match event {
            GateEvent::Acquire(PlatformClock::Pll160m) => Operation::AcquirePll,
            GateEvent::Acquire(PlatformClock::AnalogI2cMaster) => Operation::AcquireAnalogI2c,
            GateEvent::Acquire(other) => Operation::Acquire(other),
            GateEvent::Release(PlatformClock::Pll160m) => Operation::ReleasePll,
            GateEvent::Release(PlatformClock::AnalogI2cMaster) => Operation::ReleaseAnalogI2c,
            GateEvent::Release(other) => Operation::Release(other),
        });
    });
    (log.clone(), Port(log), platform)
}

#[test]
fn the_pll_source_brackets_the_modem_gate_and_the_analog_clock_goes_to_the_platform() {
    let (log, mut port, mut platform) = setup();
    let mut clocks = ModemClocks::new();
    let phy = ModemClockModule::Phy;
    execute_acquire(&mut clocks, phy, &mut port, &mut platform);
    assert_eq!(
        platform.held(),
        [PlatformClock::Pll160m, PlatformClock::AnalogI2cMaster]
    );
    assert_eq!(
        *log.borrow(),
        [
            Operation::PreparePowerState,
            Operation::Device(ModemClockDevice::ModemAdcCommonFe, true),
            Operation::Device(ModemClockDevice::ModemPrivateFe, true),
            Operation::AcquirePll,
            Operation::Device(ModemClockDevice::PllSourceGate, true),
            Operation::AcquireAnalogI2c,
            Operation::Device(ModemClockDevice::WifiBaseband80x1, true),
        ]
    );

    log.borrow_mut().clear();
    execute_release(&mut clocks, phy, &mut port, &mut platform);
    assert!(platform.held().is_empty());
    assert_eq!(
        *log.borrow(),
        [
            Operation::Device(ModemClockDevice::ModemAdcCommonFe, false),
            Operation::Device(ModemClockDevice::ModemPrivateFe, false),
            Operation::Device(ModemClockDevice::PllSourceGate, false),
            Operation::ReleasePll,
            Operation::ReleaseAnalogI2c,
            Operation::Device(ModemClockDevice::WifiBaseband80x1, false),
            Operation::WithdrawPowerState,
        ]
    );
}

/// The PHY's registration runs before Wi-Fi's power-up: its first
/// baseband register access already has the published modem power state,
/// the first edge of any hold.
#[test]
fn phy_and_calibration_publish_power_before_any_clock_edge() {
    for module in [ModemClockModule::Phy, ModemClockModule::PhyCalibration] {
        let (log, mut port, mut platform) = setup();
        let mut clocks = ModemClocks::new();
        execute_acquire(&mut clocks, module, &mut port, &mut platform);
        let operations = log.borrow();
        assert_eq!(operations.first(), Some(&Operation::PreparePowerState));
        assert!(operations.contains(&Operation::Device(ModemClockDevice::WifiBaseband80x1, true)));
        if module == ModemClockModule::PhyCalibration {
            assert!(operations.contains(&Operation::Device(ModemClockDevice::WifiBaseband, true)));
        }
        drop(operations);
        execute_release(&mut clocks, module, &mut port, &mut platform);
    }
}

fn execute_acquire(
    clocks: &mut ModemClocks,
    module: ModemClockModule,
    port: &mut impl ModemClockPort<PowerState = ()>,
    platform: &mut RecordingGates,
) {
    oer_chips_family_radio_modem_clock::execution::acquire(
        clocks,
        super::super::Module(module),
        &mut ModemExecution { port, platform },
    );
}

fn execute_release(
    clocks: &mut ModemClocks,
    module: ModemClockModule,
    port: &mut impl ModemClockPort<PowerState = ()>,
    platform: &mut RecordingGates,
) {
    oer_chips_family_radio_modem_clock::execution::release(
        clocks,
        super::super::Module(module),
        &mut ModemExecution { port, platform },
    );
}
