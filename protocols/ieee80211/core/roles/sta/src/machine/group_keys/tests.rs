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

/// What a key needs: nothing once it is installed, its ID free, a place.
#[test]
fn a_key_needs_its_id_and_a_place() {
    let none = CcmpPacketNumber::ZERO;
    let mut keys = GroupKeys::new(2);
    assert_eq!(keys.next(id(1), &key(1), none), Next::Install);
    keys.installed(id(1), key(1), none);
    assert_eq!(keys.next(id(1), &key(1), none), Next::Installed);
    assert_eq!(keys.next(id(1), &key(2), none), Next::Remove(id(1)));
    assert_eq!(keys.next(id(2), &key(1), none), Next::Install);
    keys.installed(id(2), key(1), none);
    assert_eq!(keys.next(id(2), &key(9), none), Next::Remove(id(2)));
    let oldest = keys.next(id(3), &key(3), none);
    assert_eq!(oldest, Next::Remove(id(1)), "the oldest");
    keys.removed(id(1));
    assert_eq!(keys.next(id(3), &key(3), none), Next::Install);
    keys.rest();
    assert!(keys.is_empty());
}

/// A key told again is raised by a higher packet number alone, and by each once.
#[test]
fn a_key_told_again_is_raised_and_never_lowered() {
    let mut keys = GroupKeys::new(2);
    keys.installed(id(1), key(1), upto(5));
    for (told, next) in [(5, Next::Installed), (4, Next::Installed), (9, Next::Raise)] {
        assert_eq!(keys.next(id(1), &key(1), upto(told)), next);
    }
    keys.raised(id(1), upto(9));
    assert_eq!(keys.next(id(1), &key(1), upto(9)), Next::Installed);
    assert_eq!(keys.next(id(1), &key(1), upto(6)), Next::Installed);
}

/// A frame under the newer key replaces the older, and one under the older nothing.
#[test]
fn a_frame_under_a_newer_key_replaces_the_older_ones() {
    let mut keys = GroupKeys::new(3);
    for each in 1..=3 {
        keys.installed(id(each), key(each), upto(1));
    }
    keys.heard(id(1));
    assert_eq!(keys.replaced(), None);
    keys.heard(id(3));
    for older in [1, 2] {
        assert_eq!(keys.replaced(), Some(id(older)));
        keys.removed(id(older));
    }
    assert_eq!(keys.replaced(), None);
    keys.heard(id(2));
    assert_eq!(keys.replaced(), None, "it is there no more");
}
