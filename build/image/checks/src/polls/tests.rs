use super::*;

const PSRAM: u32 = 0x5000_0000;
const SRAM: u32 = 0x2f00_0000;

fn poll(function: &str, reads: Reads, ends: Ends) -> Poll {
    Poll {
        site: 0x5001_0000,
        function: function.to_owned(),
        source: Some("src/app.rs:9".to_owned()),
        reads,
        ends,
    }
}

fn cached() -> Reads {
    Reads::Cached {
        addresses: vec![PSRAM],
    }
}

fn table() -> Reads {
    Reads::JumpTable {
        addresses: vec![PSRAM],
    }
}

fn of(poll: Poll) -> Polls {
    Polls { polls: vec![poll] }
}

#[test]
fn an_address_is_cached_where_one_of_its_values_lies_behind_the_cache() {
    let region = [Region::new(PSRAM, 0x1000).expect("a region")];
    let exact = |addresses: &[u32]| {
        LoadAddress::Exact(
            addresses
                .iter()
                .map(|&address| oer_portable_values_address_space::Address::new(address))
                .collect(),
        )
    };
    let last = PSRAM + 0xfff;
    assert_eq!(
        reads(&exact(&[last]), &region, &[]),
        Reads::Cached {
            addresses: vec![last]
        }
    );
    assert_eq!(
        reads(&exact(&[last + 1]), &region, &[]),
        Reads::Uncached {
            addresses: vec![last + 1]
        }
    );
    assert!(matches!(
        reads(&exact(&[SRAM, PSRAM]), &region, &[]),
        Reads::Cached { .. }
    ));
    assert_eq!(reads(&LoadAddress::Stack, &region, &[]), Reads::Stack);
    assert_eq!(reads(&LoadAddress::Unread, &region, &[]), Reads::Unread);
}

/// A `match` whose arm the compiler knows reads one word of its jump table: by the place of the word, and only where
/// every value of the address is such a word.
#[test]
fn a_word_of_a_jump_table_is_told_apart() {
    let region = [Region::new(PSRAM, 0x1000).expect("a region")];
    let at = oer_portable_values_address_space::Address::new;
    let tables = [Table {
        start: at(PSRAM + 0x10),
        words: Some(vec![PSRAM; 2]),
    }];
    let read = |addresses: &[u32]| {
        let exact = addresses.iter().map(|&address| at(address)).collect();
        reads(&LoadAddress::Exact(exact), &region, &tables)
    };
    let (first, last, behind) = (PSRAM + 0x10, PSRAM + 0x14, PSRAM + 0x18);
    assert_eq!(
        read(&[first, last]),
        Reads::JumpTable {
            addresses: vec![first, last]
        }
    );
    for addresses in [vec![behind], vec![last, behind], vec![PSRAM]] {
        assert_eq!(read(&addresses), Reads::Cached { addresses });
    }
    // The SRAM is lawful, whoever reads it.
    assert!(matches!(read(&[SRAM]), Reads::Uncached { .. }));
}

#[test]
fn a_wait_on_a_cached_a_stack_s_or_an_unread_word_is_refused_and_an_update_is_not() {
    let uncached = || Reads::Uncached {
        addresses: vec![SRAM],
    };
    for (reads, ends, lawful) in [
        (cached(), Ends::Waits, false),
        (cached(), Ends::Counts, false),
        (cached(), Ends::CountsTo(FEW), true),
        (cached(), Ends::CountsTo(FEW + 1), false),
        (cached(), Ends::Settles, true),
        (uncached(), Ends::Waits, true),
        (uncached(), Ends::Counts, true),
        (table(), Ends::Waits, false),
        (table(), Ends::Counts, true),
        (Reads::Stack, Ends::Waits, false),
        (Reads::Stack, Ends::Counts, true),
        (Reads::Unread, Ends::Waits, false),
        (Reads::Unread, Ends::Counts, true),
        (Reads::Unread, Ends::Settles, true),
        (Reads::Unread, Ends::CountsTo(FEW + 1), true),
    ] {
        let polls = of(poll("app::wait", reads, ends));
        assert_eq!(held(&polls, &[]).is_ok(), lawful, "{polls:?}");
    }
    let refusal = held(&of(poll("app::wait", cached(), Ends::Waits)), &[])
        .expect_err("a cached word")
        .to_string();
    assert!(
        refusal.contains(
            "0x50010000 in app::wait at src/app.rs:9: waits, reads 0x50000000, behind the data cache"
        ),
        "{refusal}"
    );
}

#[test]
fn a_declared_function_may_poll_a_cached_word_and_must() {
    let declared = ["probe::poll".to_owned()];
    assert!(held(&of(poll("probe::poll", cached(), Ends::Waits)), &declared).is_ok());
    // The name covers no other function, and no address that is not read.
    assert!(held(&of(poll("probe::other", cached(), Ends::Waits)), &declared).is_err());
    assert!(
        held(
            &of(poll("probe::poll", Reads::Unread, Ends::Waits)),
            &declared
        )
        .is_err()
    );
    // The word has moved into the SRAM: what the probe is for is gone.
    let moved = Reads::Uncached {
        addresses: vec![SRAM],
    };
    let refusal = held(&of(poll("probe::poll", moved, Ends::Waits)), &declared)
        .expect_err("no cached poll")
        .to_string();
    assert!(refusal.contains("`probe::poll`"), "{refusal}");
}
