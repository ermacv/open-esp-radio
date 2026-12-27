use super::*;
use crate::Site;
use oer_portable_values_address_space::Image;

/// Four functions of 0x100 octets each: `copy` calls nothing, `send` has
/// `fill` inlined into it and `put` into that, and `wait` lies last.
struct Four;

impl Code for Four {
    fn at(&self, address: Address<Image>) -> Result<Option<Site>> {
        let site = |function: &str, inlined: &[&str]| {
            Some(Site {
                function: function.to_owned(),
                inlined: inlined.iter().map(|name| (*name).to_owned()).collect(),
            })
        };
        Ok(match address.get() {
            0x100..0x200 => site("copy", &[]),
            0x200..0x240 => site("send", &["fill"]),
            0x240..0x280 => site("send", &["fill", "put"]),
            0x280..0x300 => site("send", &[]),
            0x300..0x400 => site("wait", &[]),
            _ => None,
        })
    }
}

fn sample(level: u8, pc: u32, caller: u32) -> Sample {
    Sample {
        pc: Address::new(pc),
        caller: (caller != 0).then(|| Address::new(caller)),
        level: Some(level),
    }
}

fn account(ticks: u32, missed: u32) -> Account {
    Account { ticks, missed }
}

#[test]
fn a_row_is_a_function_at_a_level_with_what_was_inlined_and_who_called() {
    let samples = [
        // The return into `send`, and one that is its last octet but one: the
        // call was `wait`'s last instruction.
        sample(0, 0x104, 0x284),
        sample(0, 0x104, 0x284),
        sample(0, 0x108, 0x400),
        // Its own return address names no caller.
        sample(0, 0x290, 0x2a0),
        sample(0, 0x210, 0),
        sample(0, 0x250, 0),
        sample(0, 0x250, 0),
        sample(0, 0x250, 0),
        sample(3, 0x104, 0),
        sample(0, 0x900, 0x284),
    ];
    let table = Table::of(account(10, 0), &samples, &Four).unwrap();
    let row = |level, function: Option<&str>, samples, own| Row {
        level: Some(level),
        function: function.map(str::to_owned),
        samples,
        own,
        inlined: Vec::new(),
        callers: Vec::new(),
    };
    let chain = |chain: &[&str], samples| Inlined {
        chain: chain.iter().map(|name| (*name).to_owned()).collect(),
        samples,
    };
    assert_eq!(
        table.rows(),
        [
            Row {
                inlined: vec![chain(&["fill", "put"], 3), chain(&["fill"], 1)],
                ..row(0, Some("send"), 5, 1)
            },
            Row {
                callers: vec![("send".to_owned(), 2), ("wait".to_owned(), 1)],
                ..row(0, Some("copy"), 3, 3)
            },
            row(0, None, 1, 1),
            row(3, Some("copy"), 1, 1),
        ]
    );
}

#[test]
fn a_share_is_of_the_samples_and_has_its_error() {
    let samples: Vec<_> = (0..4000)
        .map(|index| sample(0, if index < 2400 { 0x104 } else { 0x304 }, 0))
        .collect();
    let table = Table::of(account(4000, 0), &samples, &Four).unwrap();
    let shares = table.shares().unwrap();
    assert_eq!(shares.of(2400), Permille(600));
    // The root of 0.6 * 0.4 / 4000 is 0.0077.
    assert_eq!(shares.error(2400), Permille(8));
    let text = table.to_string();
    assert!(
        text.starts_with("4000 ticks, 0 missed, 4000 samples\n"),
        "{text}"
    );
    assert!(text.contains("within 0.8 points"), "{text}");
    assert!(text.contains(" 60.0 %   60.0 %  copy"), "{text}");
}

#[test]
fn above_one_missed_in_a_hundred_there_are_counts_and_no_shares() {
    let samples = [sample(0, 0x104, 0); 3];
    let of = |ticks, missed| Table::of(account(ticks, missed), &samples, &Four).unwrap();
    assert!(of(200, 2).shares().is_ok());
    let table = of(200, 3);
    assert_eq!(table.shares().unwrap_err(), Missed(account(200, 3)));
    let text = table.to_string();
    assert!(text.contains("3 of 200 samples were missed"), "{text}");
    assert!(!text.contains('%'), "{text}");
    assert!(text.contains("copy"), "{text}");
}

#[test]
fn a_session_without_samples_is_an_empty_table() {
    let table = Table::of(account(0, 0), &[], &Four).unwrap();
    assert!(table.rows().is_empty());
    assert_eq!(table.shares().unwrap().of(0), Permille(0));
    assert!(
        table
            .to_string()
            .starts_with("0 ticks, 0 missed, 0 samples\n")
    );
}
