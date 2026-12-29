//! Each pair that leaves out steps of the vendor's parts where the vendor makes one of them no more, makes another in its
//! place, or makes it twice.

use oer_analysis_journal_run::planes::Time;
use oer_portable_machine_model::{RawAccess, RunDuration, Width};
use oer_soc_espressif_esp32s31_hal::analog_i2c::Host;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::Command;
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use super::*;
use crate::pairs::{
    Expected, Pair, bt_tx_pwctrl, crystal_duty, dco_control, dis_hw_set_freq, frequency_table,
    mac_address, mac_quiet, mac_stop, open_i2c, pbus_memory, tsens_init, txdc_pwdet, xpd_rf,
};

fn access((region, offset): Place, direction: Direction, value: u32) -> Step {
    Step::Access(RawAccess {
        region,
        offset,
        width: Width::Word,
        direction,
        value,
    })
}

fn command(address: Address) -> Step {
    Step::Command(Command {
        host: Host::Host1,
        direction: ReadWrite::Read,
        address,
        byte: 0,
    })
}

/// The steps of a vendor who makes `gone`, over words of `fill`; the write that [`Gone::ReadOfAWrite`] stands before is
/// among them.
fn made(gone: &[Gone], fill: u32) -> Vec<Step> {
    let mut words = std::collections::BTreeMap::new();
    let mut steps = Vec::new();
    for gone in gone {
        let at = |(region, offset): Place| (region.name(), offset);
        let mut write = |place, value| {
            words.insert(at(place), value);
            access(place, Direction::Write, value)
        };
        match *gone {
            Gone::Store { place, value } => steps.push(write(place, value)),
            Gone::Analog(address) => steps.push(command(address)),
            Gone::Read(place) | Gone::ReadOfAWrite(place) | Gone::Change { place, .. } => {
                let held = *words.entry(at(place)).or_insert(fill);
                steps.push(access(place, Direction::Read, held));
                match *gone {
                    Gone::Change { clears, sets, .. } => {
                        words.insert(at(place), held & !clears | sets);
                        steps.push(access(place, Direction::Write, held & !clears | sets));
                    }
                    Gone::ReadOfAWrite(_) => steps.push(access(place, Direction::Write, held)),
                    _ => {}
                }
            }
        }
    }
    steps
}

/// `step` as another one: a write of another value, a read of the next word, a command to the next register.
fn other(step: Step) -> Step {
    match step {
        Step::Access(access) if access.direction == Direction::Write => Step::Access(RawAccess {
            value: access.value ^ 1 << 27,
            ..access
        }),
        Step::Access(access) => Step::Access(RawAccess {
            offset: access
                .offset
                .checked_add(Offset::new(4))
                .expect("an offset in a block"),
            ..access
        }),
        Step::Command(command) => Step::Command(Command {
            direction: ReadWrite::Write,
            ..command
        }),
        step => panic!("no step of these: {step:?}"),
    }
}

/// `expected` of `vendor` is another as soon as one of its steps lacks, is another or comes twice.
fn parts_on_each(expected: impl Fn(&[Step]) -> Vec<Step>, vendor: &[Step]) {
    let whole = expected(vendor);
    assert!(
        !whole.iter().any(|step| matches!(step, Step::Lacks(_))),
        "{whole:?}"
    );
    for (at, step) in vendor.iter().enumerate() {
        if matches!(step, Step::Time(_)) {
            continue;
        }
        let changed = |by: &[Step]| {
            let mut steps = vendor.to_vec();
            steps.splice(at..=at, by.iter().copied());
            expected(&steps)
        };
        assert_ne!(changed(&[]), whole, "without {}", step.text());
        assert_ne!(
            changed(&[other(*step)]),
            whole,
            "with another {}",
            step.text()
        );
        assert_ne!(
            changed(&[*step, *step]),
            whole,
            "with {} twice",
            step.text()
        );
    }
}

/// The expectation of `pair`'s first case.
fn of<C: Copy>(pair: &Pair<C>) -> impl Fn(&[Step]) -> Vec<Step> {
    let expected = pair.expected;
    let case = *pair.cases.first().expect("a pair has a case");
    move |vendor| match expected {
        Expected::Call(expected) | Expected::Start { pair: expected, .. } => expected(vendor),
        Expected::Case(expected) => expected(case, vendor),
    }
}

#[test]
fn a_step_goes_by_its_whole_name_and_the_rest_stays() {
    let place = (fe::REGION, Offset::new(0x40));
    let beside = access((fe::REGION, Offset::new(0x44)), Direction::Write, 5);
    let gone = [Gone::Change {
        place,
        clears: 0xf0,
        sets: 1,
    }];
    let vendor = |written| {
        [
            beside,
            access(place, Direction::Read, 0xff00_00f2),
            access(place, Direction::Write, written),
            beside,
        ]
    };
    assert_eq!(left_out(&vendor(0xff00_0003), &gone), [beside, beside]);
    let another = vendor(0xff00_0013);
    let mut kept = vec![Step::Lacks(gone[0])];
    kept.extend(another);
    assert_eq!(left_out(&another, &gone), kept);
}

/// A read before a write of its word is no read by itself, and one by itself is not before a write.
#[test]
fn a_read_is_told_from_the_one_that_begins_a_change() {
    let place = (fe::REGION, Offset::new(0x40));
    let read = access(place, Direction::Read, 7);
    let write = access(place, Direction::Write, 7);
    let steps = [read, write, read];
    assert_eq!(left_out(&steps, &[Gone::Read(place)]), [read, write]);
    assert_eq!(
        left_out(&steps, &[Gone::ReadOfAWrite(place)]),
        [write, read]
    );
}

#[test]
fn the_sensor_s_two_pairs_part() {
    parts_on_each(
        of(&tsens_init::PAIR),
        &made(&tsens_init::READOUT_AND_LEAF, 0),
    );
    parts_on_each(of(&tsens_init::POWER), &made(&[tsens_init::LEAF], 0));
}

/// Over ones a bit that a change sets does not show, and over zeros none that it clears: each start by its own.
#[test]
fn the_mac_s_stop_parts() {
    for (pair, fill) in [(mac_stop::PAIR, u32::MAX), (mac_stop::OVER_ZEROS, 1)] {
        parts_on_each(of(&pair), &made(&mac_stop::GONE, fill));
    }
}

#[test]
fn what_the_vendor_reads_and_drops_parts() {
    parts_on_each(of(&dis_hw_set_freq::PAIR), &made(&dis_hw_set_freq::GONE, 0));
    parts_on_each(of(&mac_address::PAIR), &made(&mac_address::GONE, 0));
    parts_on_each(of(&xpd_rf::PAIR), &made(&xpd_rf::GONE, 0));
    parts_on_each(of(&mac_quiet::PAIR), &made(&mac_quiet::COUNTED, 0));
    parts_on_each(of(&txdc_pwdet::PAIR), &made(&txdc_pwdet::KEPT, 0));
}

#[test]
fn what_the_vendor_reads_back_parts() {
    parts_on_each(of(&frequency_table::PAIR), &made(&frequency_table::GONE, 0));
    let bounds = pbus_memory::BOUNDS.map(|bound| Gone::Read((fe::REGION, bound)));
    parts_on_each(of(&pbus_memory::PAIR), &made(&bounds, 0));
}

#[test]
fn a_transaction_that_is_left_out_parts() {
    parts_on_each(of(&crystal_duty::PAIR), &made(&crystal_duty::INITIAL, 0));
    parts_on_each(of(&bt_tx_pwctrl::PAIR), &made(&bt_tx_pwctrl::CAPTURE, 0));
}

/// The control's first read, and the field that the last write puts back.
#[test]
fn the_control_of_the_dc_offset_parts() {
    let place = (fe::REGION, dco_control::CONTROL);
    let (read, write) = (Direction::Read, Direction::Write);
    let (stood, cleared) = (u32::MAX, u32::MAX & !dco_control::FIELD);
    let vendor = [
        access(place, read, stood),
        access(place, read, stood),
        access(place, write, cleared),
        access(place, read, cleared),
        access(place, write, stood),
    ];
    let expected = of(&dco_control::ONE_STEP);
    parts_on_each(&expected, &vendor);
    // The field is left other than it was read.
    let mut left = vendor;
    left[4] = access(place, write, stood & !(1 << 22));
    assert_ne!(expected(&left), expected(&vendor));
}

/// The opening of the bus of a registration, which finds the SAR's power off and takes two samples of the SDM.
#[test]
fn the_opening_of_the_analog_bus_parts() {
    let delay = Step::Time(Time::Hold(RunDuration::from_micros(100)));
    let sample = command(open_i2c::SDM);
    let sar = open_i2c::SAR;
    let seed = [delay, access(sar, Direction::Read, 0), sample, sample];
    let gone = open_i2c::gone(&seed);
    let (before, behind) = gone.split_at(1);
    let mut vendor = made(before, 0);
    vendor.push(delay);
    vendor.extend(made(behind, 0));
    let named = vendor.len();
    let expected = of(&open_i2c::PAIR);
    parts_on_each(
        |steps| {
            let mut steps = steps.to_vec();
            steps.extend([sample, sample]);
            expected(&steps)
        },
        &vendor[..named],
    );
}
