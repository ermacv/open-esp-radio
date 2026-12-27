//! Every word of the PHY behind an operation: what a close and a wake leave as it was, and a
//! registration behind another.

use oer_soc_espressif_esp32s31_testing_models::phy::baseband::{
    Comparator, Measurement, TxDcMeasurement, TxDcScript,
};
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::{
    Conversion, Samples, Sar, SarScript,
};

use super::super::state::{every, leaves, parted};
use super::*;

/// Devices whose every answer follows from what was written, and none from how often they were
/// asked: two runs of one procedure are answered alike.
fn devices() -> Devices {
    let mut devices = models_of(HostScript::Idle(HostIdle::AtFirstRead));
    devices.fe.sar = Sar::new(SarScript {
        ready: Conversion::After(0),
        // The power detector's bowl over the two DCO codes, its least at 261 and 253.
        samples: Samples::OfDcos(|[i, q]| {
            let squared = |code: u16, least: u16| u32::from(code.abs_diff(least)).pow(2);
            let rise = (squared(i, 261) + squared(q, 253)) * 182 / 1_000;
            u16::try_from(1_646 + rise).unwrap_or(u16::MAX)
        }),
    });
    devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
        ready: Measurement::After(0),
        i: Comparator::Constant(true),
        q: Comparator::Constant(false),
    });
    devices
}

/// A close and a wake leave every word and every analog register as they found it, but for three
/// that the wake leaves otherwise, each as the vendor's wake does (the comparison `wake`).
#[test]
fn a_close_and_a_wake_leave_every_word_as_the_tuning_did() {
    over(devices(), |log, place, sensor| {
        let mut phy = registered(place, sensor);
        let tuned = tuned(open(&mut phy), sensor, FOURTEEN).expect("the tuning ends");
        let before = every(log);
        let closed = tuned.close(sensor.settled()).expect("the close ends");
        assert!(
            !parted(&before, &every(log)).is_empty(),
            "the close turned it off"
        );
        run(closed.wake()).expect("the wake ends");
        assert_eq!(
            parted(&before, &every(log)),
            [
                // The front end's reset pulsed (`phy_fe_txrx_reset`), which a registration does not
                // do: it ends with its two bits set, and nothing of ours clears them.
                "fe+0x440 0x00000000 -> 0x06000000",
                // The 11b receiver's window: `phy_bb_agc_reg_update` stores the whole word behind
                // `phy_reg_update_new` here, and before it in a registration.
                "wifi_bb+0x104 0x06acc7c0 -> 0x06acc7c8",
                // The TX capacitance: a tuning leaves its first image, under 0xc0, and the wake the
                // two nibbles of the channel's group (`phy_set_txcap_reset`).
                "ByteAddress { block: 107, index: 2 } Some(199) -> 0xd7",
            ]
        );
    });
}

/// What a wake leaves another wake leaves too: the words do not wander from sleep to sleep.
#[test]
fn a_second_wake_leaves_every_word_as_the_first_did() {
    over(devices(), |log, place, sensor| {
        let mut phy = registered(place, sensor);
        let mut woken = Vec::new();
        for _ in 0..2 {
            let closed = open(&mut phy)
                .close(sensor.settled())
                .expect("the close ends");
            run(closed.wake()).expect("the wake ends");
            woken.push(every(log));
        }
        let [first, second] = woken.as_slice() else {
            panic!("two wakes");
        };
        assert_eq!(parted(first, second), [""; 0]);
    });
}

#[test]
fn a_second_registration_leaves_every_word_as_the_first_did() {
    over(devices(), |log, place, sensor| {
        let phy = registered(place, sensor);
        let first = every(log);
        drop(phy);
        let _phy = registered(place, sensor);
        assert_eq!(parted(&first, &every(log)), [""; 0]);
    });
}

/// The guard's end leaves the PHY's own power, enable and reset fields off behind a whole
/// registration, which switches them on: written off once more, no word of any block changes.
#[test]
fn a_dropped_guard_leaves_the_phy_s_own_fields_off() {
    use oer_soc_espressif_esp32s31_hal::radio::phy::own_fields;
    over(devices(), |log, place, sensor| {
        drop(registered(place, sensor));
        leaves(log, || {
            place
                .module
                .take_down(|registers| own_fields::switch_off(registers))
        });
    });
}
