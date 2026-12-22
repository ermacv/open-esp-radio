use super::*;

fn id(key_id: u8) -> GroupKeyId {
    GroupKeyId::new(key_id).unwrap()
}

fn key(material: u8) -> Ccmp128Key {
    Ccmp128Key::new(&[material; 16])
}

/// What a key needs: nothing once it is installed, its ID free, a place.
#[test]
fn a_key_needs_its_id_and_a_place() {
    let mut keys = GroupKeys::new(2);
    assert_eq!(keys.next(id(1), &key(1)), Next::Install);
    keys.installed(id(1), key(1));
    assert_eq!(keys.next(id(1), &key(1)), Next::Installed);
    assert_eq!(keys.next(id(1), &key(2)), Next::Remove(id(1)));
    assert_eq!(keys.next(id(2), &key(1)), Next::Install);
    keys.installed(id(2), key(1));
    assert_eq!(keys.next(id(2), &key(9)), Next::Remove(id(2)));
    assert_eq!(keys.next(id(3), &key(3)), Next::Remove(id(1)), "the oldest");
    keys.removed(id(1));
    assert_eq!(keys.next(id(3), &key(3)), Next::Install);
    assert_eq!(keys.oldest(), Some(id(2)));
    keys.rest();
    assert!(keys.is_empty());
}
