use super::*;

#[test]
fn each_load_has_its_line_with_what_it_reads_and_what_ends_its_loop() {
    let poll = |site, reads, ends| Poll {
        site,
        function: "image::wait".to_owned(),
        source: (site == 1).then(|| "image.rs:7".to_owned()),
        reads,
        ends,
    };
    let text = Polls {
        polls: vec![
            poll(
                1,
                Reads::Cached {
                    addresses: vec![0x5000_0010, 0x2f00_0000],
                },
                Ends::Waits,
            ),
            poll(
                2,
                Reads::Uncached {
                    addresses: vec![0x2039_1004],
                },
                Ends::Counts,
            ),
            poll(3, Reads::Unread, Ends::Settles),
            poll(4, Reads::Stack, Ends::Waits),
            poll(
                5,
                Reads::JumpTable {
                    addresses: vec![0x5000_0020],
                },
                Ends::CountsTo(3),
            ),
        ],
    }
    .render();
    let lines: Vec<&str> = text.lines().skip(3).collect();
    assert_eq!(
        lines,
        [
            "0x00000001\twaits, reads 0x50000010 or 0x2f000000, behind the data cache\timage::wait\timage.rs:7",
            "0x00000002\tcounts, reads 0x20391004, uncached\timage::wait\t?",
            "0x00000003\tsettles, reads an address that is not read\timage::wait\t?",
            "0x00000004\twaits, reads its own stack\timage::wait\t?",
            "0x00000005\tcounts to 3 at the most, reads 0x50000020, a jump table behind the data cache\timage::wait\t?",
        ]
    );
}
