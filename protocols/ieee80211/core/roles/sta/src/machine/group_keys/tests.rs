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

/// What a word is: the key itself under this ID, or a number alone for the key of this ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Is {
    Key(u8),
    Raise(u8),
}

/// What the engine is told of the key `material` under `key_id` that comes with `number`. It is
/// told so.
fn tells(keys: &mut GroupKeys, key_id: u8, material: u8, number: u64) -> Option<Is> {
    let word = keys.word(id(key_id), &key(material), Ok(upto(number)));
    let word = word.ok().expect("it has a number")?;
    keys.told(&word);
    let (is, received) = match word {
        GroupWord::Key(told, _, received) => (Is::Key(told.get()), received),
        GroupWord::Raise(told, received) => (Is::Raise(told.get()), received),
    };
    assert_eq!(received, upto(number));
    Some(is)
}

/// A key is told once: again it is nothing, or a higher packet number alone, and each of these once.
/// Another key of its ID takes its place, and the end of the link forgets all.
#[test]
fn a_key_is_told_once_and_its_number_never_lowered() {
    let mut keys = GroupKeys::new();
    assert_eq!(tells(&mut keys, 1, 1, 5), Some(Is::Key(1)));
    let raise = Some(Is::Raise(1));
    for (number, told) in [(5, None), (4, None), (9, raise), (9, None), (6, None)] {
        assert_eq!(tells(&mut keys, 1, 1, number), told, "{number}");
    }
    assert_eq!(tells(&mut keys, 2, 3, 0), Some(Is::Key(2)));
    assert_eq!(tells(&mut keys, 1, 2, 0), Some(Is::Key(1)), "another key");
    assert_eq!(tells(&mut keys, 1, 2, 0), None);
    assert_eq!(tells(&mut keys, 2, 3, 0), None);
    keys.rest();
    assert_eq!(tells(&mut keys, 2, 3, 0), Some(Is::Key(2)));
}

/// A key that comes again under another ID is the one that is there: installed anew it would take
/// again what was received under it. Its number is that key's.
#[test]
fn a_key_told_under_another_id_is_not_a_new_one() {
    let mut keys = GroupKeys::new();
    assert_eq!(tells(&mut keys, 1, 1, 9), Some(Is::Key(1)));
    assert_eq!(tells(&mut keys, 2, 1, 0), None);
    assert_eq!(tells(&mut keys, 2, 1, 12), Some(Is::Raise(1)));
    assert_eq!(tells(&mut keys, 1, 1, 12), None);
}

/// A Key RSC that is no packet number says nothing of a key that is there, and gives no new one.
#[test]
fn a_key_without_a_number_changes_nothing() {
    let mut keys = GroupKeys::new();
    assert_eq!(tells(&mut keys, 1, 1, 9), Some(Is::Key(1)));
    // Its last two octets are no part of a packet number.
    let none = CcmpPacketNumber::from_receive_sequence([0, 0, 0, 0, 0, 0, 0, 1]);
    assert!(none.is_err());
    for key_id in [1, 2] {
        assert!(matches!(keys.word(id(key_id), &key(1), none), Ok(None)));
        assert!(keys.word(id(key_id), &key(2), none).is_err());
    }
}
