use oer_protocols_host_link_line::{
    __line, __line_octets, __word, __word_octets, Line, Texts as Shown, texts_of,
};
use oer_protocols_host_link_wire::{Image, Speaker, Speaking};

use super::*;

const fn octets_of(length: Option<usize>) -> usize {
    match length {
        Some(length) => length,
        None => panic!("a text that is too long"),
    }
}

const LINE: [u8; octets_of(__line_octets("src/a.rs", "console {} after {}"))] =
    __line(Level::Info, "src/a.rs", 7, "console {} after {}");
const WORD: [u8; octets_of(__word_octets("kept"))] = __word("kept");

fn section() -> Vec<u8> {
    [&[0][..], &LINE, &WORD].concat()
}

/// From the section of an image to its file, and from the file to a line as text: by the table
/// of its name, and by no other.
#[test]
fn a_line_of_an_image_is_shown_by_its_file() {
    let word = Text::new(1 + LINE.len() as u32).expect("the word's number");
    let texts = Texts {
        bootstrap: ImageTexts::of(&[0]).expect("an image that says nothing"),
        program: ImageTexts::of(&section()).expect("a section"),
    };
    let file = serde_json::to_vec_pretty(&texts).expect("a file");
    let read: Texts = serde_json::from_slice(&file).expect("the same file");
    assert_eq!(read, texts);
    let entries = read.program.entries().expect("its texts");
    let held = [Shown {
        name: read.program.name().expect("its name"),
        entries: &entries,
    }];
    let speaking = |table| {
        Speaking::Image(Image {
            speaker: Speaker::Program,
            table,
        })
    };
    let line = Line::new(Text::new(1).expect("a number"), (&word, (&3_u8, ())));
    let table = texts_of(&held, &speaking(Table::of(&section()))).expect("its table");
    let shown = table.show(line.text(), line.values()).expect("a line");
    assert_eq!(shown.to_string(), "console kept after 3");
    assert_eq!(shown.description.line, 7);
    // One octet of a text is another, and all of the numbers are the same.
    let mended = section()
        .iter()
        .map(|octet| if *octet == b'k' { b'K' } else { *octet })
        .collect::<Vec<_>>();
    assert!(texts_of(&held, &speaking(Table::of(&mended))).is_err());
    assert_ne!(
        ImageTexts::of(&mended).expect("a section").name,
        read.program.name
    );
}

#[test]
fn a_section_that_does_not_read_makes_no_table() {
    let refused = |section: &[u8]| ImageTexts::of(section).expect_err("no table").to_string();
    assert!(refused(&[]).contains("no section of texts"));
    let whole = section();
    assert!(
        refused(&whole[..whole.len() - 1]).contains(&format!("the text at {}", 1 + LINE.len()))
    );
    const AWAY: [u8; octets_of(__line_octets("/home/a/b.rs", ""))] =
        __line(Level::Info, "/home/a/b.rs", 1, "");
    let away = [&[0][..], &AWAY].concat();
    assert!(refused(&away).contains("a path of this machine"));
    // A word whose section has the check zero.
    const NAMELESS: [u8; octets_of(__word_octets("=8?2;87020"))] = __word("=8?2;87020");
    let nameless = [&[0][..], &NAMELESS].concat();
    assert_eq!(Table::of(&nameless), Table(0));
    assert!(refused(&nameless).contains("the name 0"));
}
