use super::*;
use crate::ours::Counting;
use oer_soc_espressif_esp32s31_testing_models::radio::stand;

fn of(case: Case) -> Vec<Step> {
    let log = JournalLog::marked(models(case));
    stand(&log, 0);
    let counter = Counting::new(&log);
    let made = run_ours(case, &counter, &log).expect("our side runs");
    made.left
}

const fn at(units: u16, mcs: u8, padding: Padding) -> Case {
    Case {
        units,
        mcs: match HeMcs::new(mcs) {
            Some(mcs) => mcs,
            None => panic!("an HE-MCS"),
        },
        guard: Guard::Ns800,
        padding,
    }
}

/// Entries that the vendor's run gives, with ours by hand: at 512 us, MCS 7 and 16 us of padding he
/// has 404.8 us for 29 symbols, and ours has 397.8 for 29.
#[test]
fn ours_is_what_is_expected_of_the_vendors_entries() {
    for (case, entry, ours) in [
        (at(16, 7, Padding::Us16), 4_238, 4_238),
        (at(32, 7, Padding::Us16), 9_796, 9_649),
        (at(16, 9, Padding::Us16), 5_652, 5_652),
        // Without padding he has a symbol more.
        (at(16, 9, Padding::None), 5_847, 5_652),
        // Less than one symbol is left to him, and nothing to ours.
        (at(4, 1, Padding::Us16), 65_533, 0),
        (at(1, 0, Padding::None), 0, 0),
    ] {
        assert_eq!(expected(case, &[Step::Answer(entry)]), [Step::Answer(ours)]);
        assert_eq!(of(case), [Step::Answer(ours)], "{case:?}");
    }
}

/// An entry that his arithmetic does not give is no table read as this pair reads it.
#[test]
fn another_entry_stays() {
    let case = at(16, 7, Padding::Us16);
    for entry in [0, 4_092, 65_533] {
        let vendor = [Step::Answer(entry)];
        assert_eq!(expected(case, &vendor), vendor);
    }
}

#[test]
fn the_three_functions_of_the_division_are_exact() {
    let mut registers = Registers::new();
    assert_eq!(widened(&registers), None);
    registers.set_float(FReg::constant::<10>(), 29.75_f32.to_bits());
    let wide = widened(&registers).unwrap();
    assert_eq!(double(&wide), Some(29.75));
    let down = rounded_down(&wide).unwrap();
    assert_eq!(double(&down), Some(29.0));
    assert_eq!(narrowed(&down).unwrap().get(Reg::A0), Some(29));
    assert_eq!(narrowed(&with_double(&registers, 3e9)), None);
}
