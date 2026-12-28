use super::*;

fn texts() -> ImageTexts {
    ImageTexts::of(&[0]).expect("an image that says nothing")
}

fn header(kind: ProgramHeaderKind, address: u64, file_offset: u64, size: u64) -> ProgramHeader {
    ProgramHeader {
        kind,
        address,
        file_offset,
        file_size: size,
        memory_size: size + 64,
        flags: 0,
    }
}

#[test]
fn the_name_is_stored_in_the_link_s_zero_and_nowhere_else() {
    let mut image = [[1; 4], [0; 4], [2; 4]].concat();
    store(&texts(), &mut image, 4).expect("the word");
    // The CRC-32C of one zero octet, taken by another program.
    assert_eq!(image, [[1; 4], [0x51, 0x53, 0x7d, 0x52], [2; 4]].concat());
    // A word that is written already, one that is another's, and one past the end.
    for at in [4, 0, 9, u64::MAX] {
        let before = image.clone();
        assert!(store(&texts(), &mut image, at).is_err(), "{at}");
        assert_eq!(image, before);
    }
}

#[test]
fn the_word_is_found_from_the_crc_s_and_from_the_segment_that_loads_it() {
    assert_eq!(in_flat(0x5001_7c50, 0x5001_002c, 0x2c).unwrap(), 0x7c50);
    assert!(in_flat(0x5000_0000, 0x5001_002c, 0x2c).is_err());
    // Constants that the entry copies are named where they are loaded, not where they run.
    assert_eq!(
        from_run_to_load(0x2f00_0124, 0x2f00_0100, 0x5001_4000).unwrap(),
        0x5001_4024
    );
    assert!(from_run_to_load(0x2f00_00fc, 0x2f00_0100, 0x5001_4000).is_err());
    let headers = [
        header(ProgramHeaderKind::Other(4), 0x2000, 0, 0x100),
        header(ProgramHeaderKind::Load, 0x1000, 0x40, 0x100),
        header(ProgramHeaderKind::Load, 0x2000, 0x140, 0x100),
    ];
    assert_eq!(in_file(&headers, 0x2010).unwrap(), 0x150);
    // Zeroed memory behind a segment's octets is in no file.
    assert!(in_file(&headers, 0x2100).is_err());
    assert!(in_file(&headers, 0xfff).is_err());
}
