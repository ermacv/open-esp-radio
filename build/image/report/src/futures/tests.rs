use super::*;

fn future(name: &str, bytes: u64, holder: Option<&str>) -> Future {
    Future {
        name: name.to_owned(),
        kind: Kind::AsyncFn,
        bytes,
        holder: holder.map(str::to_owned),
        child: 0,
        waits: Vec::new(),
    }
}

fn value(bytes: u64, reading: Reading) -> Value {
    Value {
        site: 0x5002_2fd0,
        bytes,
        poll: "image::registered".to_owned(),
        frame: "radio::poll_apart::<image::registered::{closure#0}>".to_owned(),
        source: vec!["pair.rs:310".to_owned(), "image.rs:2347".to_owned()],
        reading,
    }
}

#[test]
fn a_future_lies_in_its_holder_and_is_carried_only_where_a_copy_reads_as_it() {
    let turn = future("image::turn", 2008, Some("image::registered"));
    let returned = value(
        2692,
        Reading::Returned {
            function: "pair::up".to_owned(),
            ty: "heapless::vec::Vec<Reading, 22>".to_owned(),
        },
    );
    assert_eq!(
        turn.place(std::slice::from_ref(&returned)),
        "in image::registered's state"
    );
    let carried = value(
        2008,
        Reading::Future {
            futures: vec!["image::turn".to_owned()],
        },
    );
    assert_eq!(
        turn.place(&[returned, carried]),
        "in image::registered's state; a copy of its size in a poll 1 times (a reading)"
    );
    assert_eq!(
        future("image::host_task", 9264, None).place(&[]),
        "no future holds it"
    );
}

#[test]
fn the_report_lists_every_future_the_waits_of_those_from_512_bytes_and_the_values() {
    let mut registered = future("image::registered", 9160, Some("image::worker"));
    registered.child = 6000;
    registered.waits = vec![
        Wait {
            number: 3,
            source: Some("image.rs:2372".to_owned()),
            own: 2700,
            unseen: 0,
            members: vec![Member {
                name: "up".to_owned(),
                ty: "heapless::vec::Vec<Reading, 22>".to_owned(),
                bytes: 2692,
            }],
        },
        Wait {
            number: 4,
            source: None,
            own: 127,
            unseen: 0,
            members: Vec::new(),
        },
        // Many small members, none of them listed.
        Wait {
            number: 5,
            source: None,
            own: 128,
            unseen: 0,
            members: Vec::new(),
        },
    ];
    let held = |name: &str, bytes: u64| {
        let mut held = future(name, bytes, None);
        held.waits = vec![Wait {
            number: 0,
            source: None,
            own: 200,
            unseen: 0,
            members: vec![Member {
                name: "book".to_owned(),
                ty: "image::WaitBook".to_owned(),
                bytes: 200,
            }],
        }];
        held
    };
    let futures = Futures {
        own_limit: 512,
        futures: vec![
            registered,
            held("image::session", 512),
            held("image::short", 511),
            future("image::window", 384, None),
        ],
        values: vec![value(
            2692,
            Reading::Returned {
                function: "pair::up".to_owned(),
                ty: "heapless::vec::Vec<Reading, 22>".to_owned(),
            },
        )],
    };
    assert_eq!(
        futures.render(),
        "the runtime's futures, from the image's DWARF: 4; copies of at least 1024 B in a future's poll: 1\n\
         \n\
         every future, largest first (bytes, the most it holds of its own across a wait, bytes above its largest future, future, where it lies):\n\
         9160\t2700\t3160\timage::registered\tin image::worker's state\n\
         512\t200\t512\timage::session\tno future holds it\n\
         511\t200\t511\timage::short\tno future holds it\n\
         384\t0\t384\timage::window\tno future holds it\n\
         \n\
         what each future of at least 512 B holds across each wait (its own bytes, then the members of at least 128 B):\n\
         image::registered (9160 B):\n\
         \x20 wait 3 at image.rs:2372: 2700 of its own; up 2692 (heapless::vec::Vec<Reading, 22>)\n\
         \x20 wait 5 at ?: 128 of its own; \n\
         image::session (512 B):\n\
         \x20 wait 0 at ?: 200 of its own; book 200 (image::WaitBook)\n\
         \n\
         copies of at least 1024 B in a future's poll (bytes, the poll's future, the frame, what the value is read as, source innermost first):\n\
         2692\t0x50022fd0\timage::registered\tradio::poll_apart::<image::registered::{closure#0}>\treturned by value by pair::up: heapless::vec::Vec<Reading, 22>\tpair.rs:310 <- image.rs:2347\n"
    );
}
