use super::*;

fn id(key_id: u8) -> GroupKeyId {
    GroupKeyId::new(key_id).unwrap()
}

fn key(material: u8) -> Ccmp128Key {
    Ccmp128Key::new(&[material; 16])
}

fn upto(number: u64) -> CcmpPacketNumber {
    CcmpPacketNumber::new(number).unwrap()
}

/// What the engine is told of the key `material` under `key_id` that comes with `number`: whether
/// the key itself, or its number alone. It is told so.
fn tells(keys: &mut GroupKeys, key_id: u8, material: u8, number: u64) -> Option<bool> {
    let word = keys.word(id(key_id), &key(material), upto(number))?;
    keys.told(&word);
    match word {
        GroupWord::Key(told, _, received) => {
            assert_eq!((told, received), (id(key_id), upto(number)));
            Some(true)
        }
        GroupWord::Raise(told, received) => {
            assert_eq!((told, received), (id(key_id), upto(number)));
            Some(false)
        }
    }
}

/// A key is told once: again it is nothing, or a higher packet number alone, and each of these once.
/// Another key of its ID takes its place, and the end of the link forgets all.
#[test]
fn a_key_is_told_once_and_its_number_never_lowered() {
    let mut keys = GroupKeys::new();
    assert_eq!(tells(&mut keys, 1, 1, 5), Some(true));
    for (number, told) in [(5, None), (4, None), (9, Some(false)), (9, None), (6, None)] {
        assert_eq!(tells(&mut keys, 1, 1, number), told, "{number}");
    }
    assert_eq!(tells(&mut keys, 2, 1, 0), Some(true), "under another ID");
    assert_eq!(tells(&mut keys, 1, 2, 0), Some(true), "another key");
    assert_eq!(tells(&mut keys, 1, 2, 0), None);
    assert_eq!(tells(&mut keys, 2, 1, 0), None);
    keys.rest();
    assert_eq!(tells(&mut keys, 2, 1, 0), Some(true));
}
