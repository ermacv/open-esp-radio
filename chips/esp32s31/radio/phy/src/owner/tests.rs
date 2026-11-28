use super::*;
use crate::{PhyConfig, PhyState};
use core::mem::MaybeUninit;
use oer_portable_memory::Occupied;

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

#[test]
fn a_registered_state_never_tracked_is_due_at_once() {
    let state = PhyState::new(PhyConfig::esp32s31_default());
    assert_eq!(tracking_due(&state, at(0)), Tracking::Due);
}

#[test]
fn a_pass_is_due_once_more_than_the_period_has_passed() {
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(5_000_000)),
        Tracking::NotBefore(at(6_000_000))
    );
    assert_eq!(
        tracking_due(&state, at(6_000_000)),
        Tracking::NotBefore(at(6_000_000)),
        "exactly the period is not more than it"
    );
    assert_eq!(tracking_due(&state, at(6_000_001)), Tracking::Due);
}

#[test]
fn an_instant_before_the_last_pass_waits_for_the_period() {
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    state.mark_tracked(at(5_000_000));
    assert_eq!(
        tracking_due(&state, at(1)),
        Tracking::NotBefore(at(6_000_000))
    );
}

type Radio = oer_chips_esp32s31_hal::radio::domain::RadioDomain;

/// A test's own memory for a split's domain.
fn domain_place() -> &'static mut MaybeUninit<Radio> {
    std::boxed::Box::leak(std::boxed::Box::new(MaybeUninit::uninit()))
}

/// The one right of a fresh split, with what the reunion takes back.
fn split() -> (
    Occupied<'static, Radio>,
    oer_chips_esp32s31_hal::system::root::ProtocolPartitions,
) {
    oer_chips_esp32s31_hal::system::root::RadioHardware::for_host_test().split(domain_place())
}

/// The view a completed registration gives: a host test marks the handle
/// touched and holds no module, the domain's MMIO being the target's.
fn registered<'h, 's>(phy: &'h mut PhyHandle<'s, ChipPhy>) -> RfOpen<'h, 's, ChipPhy> {
    phy.touch();
    RfOpen::of(phy)
}

/// The view a completed close gives, from the open one.
fn closed<'h, 's>(open: RfOpen<'h, 's, ChipPhy>) -> RfClosed<'h, 's, ChipPhy> {
    RfClosed::of(open.into_handle())
}

/// The view a completed wake gives, from the closed one.
fn woken<'h, 's>(closed: RfClosed<'h, 's, ChipPhy>) -> RfOpen<'h, 's, ChipPhy> {
    RfOpen::of(closed.into_handle())
}

/// A place from a fresh split's right.
fn place(
    partitions: oer_chips_esp32s31_hal::system::root::ProtocolPartitions,
    memory: &mut MaybeUninit<PhyState>,
) -> PhyPlace<'_, ChipPhy> {
    PhyPlace::new(partitions.phy, memory)
}

#[test]
fn the_last_pass_outlives_rf_closed() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let mut phy = place(partitions, &mut memory).fill();
    phy.parts().0.mark_tracked(at(7));
    let closed = closed(registered(&mut phy));
    assert_eq!(closed.state().tracked_at(), Some(at(7)));
    let open = woken(closed);
    assert_eq!(open.state().tracked_at(), Some(at(7)));
}

#[test]
fn the_calibration_cache_is_the_live_state_s() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let mut phy = place(partitions, &mut memory).fill();
    let open = registered(&mut phy);
    let identity = crate::PhyCalibrationIdentity {
        rf_cal_version: 7,
        base_mac_address: [1, 2, 3, 4, 5, 6],
        mac_extension: 0x0908,
    };
    let before = *open.calibration_cache(identity).snapshot();
    // A later write to the registered state is in the next capture: the
    // reading is of the state as it is, not of the registration's end.
    let phy = open.into_handle();
    phy.parts().0.apply_rc_calibration(45);
    let open = RfOpen::of(phy);
    let after = open.calibration_cache(identity);
    assert!(after.matches(identity));
    assert_ne!(*after.snapshot(), before);
    assert_eq!(
        after.snapshot(),
        open.state().calibration_cache(identity).snapshot()
    );
}

/// A registration touches the handle; the fill's and a never registered
/// place's do not: what the take-down reads.
#[test]
fn only_a_registration_touches_the_hardware() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let mut phy = place(partitions, &mut memory).fill();
    assert_eq!(phy.hardware(), Hardware::Untouched);
    let open = registered(&mut phy);
    let closed = closed(open);
    let _ = closed.state();
    assert_eq!(phy.hardware(), Hardware::Touched);
    let phy = phy.into_place().fill();
    assert_eq!(phy.hardware(), Hardware::Untouched, "the next fill is new");
}

/// A registration on a touched handle first takes it down, once: the
/// hardware's take-down, then a new state, not touched; on a handle never
/// touched nothing is taken down.
#[test]
fn a_registration_on_a_touched_handle_first_takes_it_down() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let mut phy = place(partitions, &mut memory).fill();
    let mut downs = 0;
    let writes = phy.renew(|_right| {
        downs += 1;
        TakeDownWrites::NOTHING
    });
    assert_eq!(
        (downs, writes),
        (0, TakeDownWrites::NOTHING),
        "never touched"
    );
    registered(&mut phy).set_calibration_threshold(crate::CalibrationThreshold::Diagnostic(0));
    phy.parts().0.mark_tracked(at(9));
    let missed = TakeDownWrites {
        close_control: Written::Missed,
        bluetooth_restore: Written::Made,
    };
    let writes = phy.renew(|_right| {
        downs += 1;
        missed
    });
    assert_eq!(
        (downs, writes),
        (1, missed),
        "the take-down's writes are answered"
    );
    assert_eq!(phy.hardware(), Hardware::Untouched);
    let open = registered(&mut phy);
    assert_eq!(open.state().tracked_at(), None, "a new state");
    assert_eq!(
        open.state()
            .temperature_tracking_debug()
            .calibration_threshold_override(),
        None
    );
}

#[test]
fn a_threshold_reaches_the_registered_state() {
    let (_radio, partitions) = split();
    let mut memory = MaybeUninit::uninit();
    let mut phy = place(partitions, &mut memory).fill();
    let mut open = registered(&mut phy);
    open.set_calibration_threshold(crate::CalibrationThreshold::Diagnostic(0));
    assert_eq!(
        open.state()
            .temperature_tracking_debug()
            .calibration_threshold_override(),
        Some(0)
    );
}

#[test]
fn the_right_goes_back_to_the_reunion_and_the_next_split_hands_it_out_again() {
    let (radio, partitions) = split();
    let oer_chips_esp32s31_hal::system::root::ProtocolPartitions {
        wifi,
        wifi_coex,
        phy: right,
    } = partitions;
    let mut memory = MaybeUninit::uninit();
    let phy = PhyPlace::new(right, &mut memory).fill();
    let right = phy.into_place().into_right();
    let hardware = oer_chips_esp32s31_hal::system::root::RadioHardware::reunite(
        radio,
        oer_chips_esp32s31_hal::system::root::ProtocolPartitions {
            wifi,
            wifi_coex,
            phy: right,
        },
    );
    let (_radio, partitions) = hardware.split(domain_place());
    let _place = place(partitions, &mut memory);
}

/// What the slot owed, as the take-down writes it back.
#[derive(Debug, PartialEq)]
enum Wrote {
    TxDc,
    TxIq,
    RxDco(oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField),
    Read(oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister),
    Write(
        oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
        u8,
    ),
}

/// A record of the writes; each high register reads `byte`, and an analog
/// access from `fail_at` on misses its bound.
struct Record {
    wrote: std::vec::Vec<Wrote>,
    byte: u8,
    fail_at: usize,
}

impl Record {
    fn new(byte: u8, fail_at: usize) -> Self {
        Self {
            wrote: std::vec::Vec::new(),
            byte,
            fail_at,
        }
    }

    fn analog(&mut self, wrote: Wrote) -> Result<(), ()> {
        let missed = self.wrote.len() >= self.fail_at;
        self.wrote.push(wrote);
        if missed { Err(()) } else { Ok(()) }
    }
}

impl WriteBackPort for Record {
    type Error = ();
    fn txdc(&mut self, _fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxDcPwdetFields) {
        self.wrote.push(Wrote::TxDc);
    }
    fn txiq(
        &mut self,
        _fields: oer_chips_esp32s31_hal::radio::phy::baseband::TxIqToneControlFields,
    ) {
        self.wrote.push(Wrote::TxIq);
    }
    fn rx_dco(&mut self, field: oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField) {
        self.wrote.push(Wrote::RxDco(field));
    }
    fn read(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
    ) -> Result<u8, ()> {
        self.analog(Wrote::Read(register)).map(|()| self.byte)
    }
    fn write(
        &mut self,
        register: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister,
        value: u8,
    ) -> Result<(), ()> {
        self.analog(Wrote::Write(register, value))
    }
}

#[test]
fn what_was_owed_is_written_back_newest_rx_dco_first() {
    use oer_chips_esp32s31_hal::radio::domain::Owed;
    use oer_chips_esp32s31_hal::radio::phy::rx_dco::RxDcoControlField;
    let (first, second) = (
        RxDcoControlField::for_host_test(1),
        RxDcoControlField::for_host_test(2),
    );
    let cases = [
        (Owed::Nothing, std::vec![]),
        (Owed::TxDcPwdet(Default::default()), std::vec![Wrote::TxDc]),
        (
            Owed::TxIqToneControl(Default::default()),
            std::vec![Wrote::TxIq],
        ),
        (
            Owed::RxDcoControl(first, None),
            std::vec![Wrote::RxDco(first)],
        ),
        (
            Owed::RxDcoControl(second, Some(first)),
            std::vec![Wrote::RxDco(second), Wrote::RxDco(first)],
        ),
    ];
    for (owed, expected) in cases {
        let mut record = Record::new(0, usize::MAX);
        assert_eq!(write_back(&mut record, owed), Written::NotNeeded);
        assert_eq!(record.wrote, expected);
    }
}

/// The Bluetooth control's low byte goes to both low registers and its
/// high field into each high register's other lanes as read; a miss is
/// recorded and every register is still attempted (a high register whose
/// read missed has no byte to merge, so it is not written).
#[test]
fn the_bluetooth_control_is_written_back_whole_and_a_miss_is_recorded() {
    use oer_chips_esp32s31_hal::radio::domain::Owed;
    use oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlRegister as Register;
    let high = oer_chips_esp32s31_hal::radio::phy::i2c::analog_i2c::bbtop::bluetooth_tx_power_high_0::BLUETOOTH_TX_POWER_HIGH_0
        .value_in(0xff);
    let owed = Owed::BluetoothTxPowerControl { low: 0x5a, high };
    let byte = 0x00;
    let mut record = Record::new(byte, usize::MAX);
    assert_eq!(write_back(&mut record, owed), Written::Made);
    assert_eq!(
        record.wrote,
        [
            Wrote::Write(Register::Low0, 0x5a),
            Wrote::Write(Register::Low1, 0x5a),
            Wrote::Read(Register::High0),
            Wrote::Write(Register::High0, high.apply(byte)),
            Wrote::Read(Register::High1),
            Wrote::Write(Register::High1, high.apply(byte)),
        ]
    );
    let mut missed = Record::new(byte, 1);
    assert_eq!(write_back(&mut missed, owed), Written::Missed);
    assert_eq!(
        missed.wrote,
        [
            Wrote::Write(Register::Low0, 0x5a),
            Wrote::Write(Register::Low1, 0x5a),
            Wrote::Read(Register::High0),
            Wrote::Read(Register::High1),
        ],
        "every register is still attempted"
    );
}
