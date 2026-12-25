extern crate std;

use std::{
    collections::hash_map::DefaultHasher,
    format,
    hash::{Hash, Hasher},
};

use super::{Generation, GenerationSource, Stamp};
use crate::{DomainInstant, Monotonic};

fn hash<T: Hash>(value: T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// A test port's domain.
enum Port {}

/// Generation `jumps` of the radio-clock relation opened in `epoch`.
fn generation(epoch: u32, jumps: u32) -> Generation<Port, Monotonic> {
    let mut source = GenerationSource::new(epoch);
    for _ in 0..jumps {
        source.jump();
    }
    source.current()
}

fn stamp(micros: u64, jumps: u32) -> Stamp<Port, Monotonic> {
    Stamp {
        at: DomainInstant::from_micros(micros),
        generation: generation(0, jumps),
    }
}

#[test]
fn a_generation_source_starts_in_its_epoch_and_moves_at_each_break() {
    let mut source = GenerationSource::<Port, Monotonic>::new(7);
    let first = source.current();
    assert_eq!((first.epoch(), first.jump()), (7, 0));
    let second = source.jump();
    assert_ne!(first, second);
    assert_eq!((second.epoch(), second.jump()), (7, 1));
    assert_eq!(source.current(), second);
    // Two owners in different epochs never share a generation.
    assert_ne!(GenerationSource::<Port, Monotonic>::new(8).current(), first);
}

#[test]
fn a_generation_and_its_source_are_compared_by_epoch_and_jump() {
    let generation = generation(0, 1);
    assert_ne!(hash(generation), hash(self::generation(0, 2)));
    assert_ne!(hash(generation), hash(self::generation(1, 1)));
    assert_eq!(
        format!("{generation:?}"),
        "Generation { epoch: 0, jump: 1 }"
    );
    let source = GenerationSource::<Port, Monotonic>::new(7);
    assert_eq!(source, GenerationSource::new(7));
    assert_ne!(source, GenerationSource::new(8));
    assert_eq!(
        format!("{source:?}"),
        "GenerationSource { current: Generation { epoch: 7, jump: 0 } }"
    );
}

#[test]
fn a_stamp_is_compared_by_every_field() {
    assert_ne!(stamp(1, 0), stamp(2, 0));
    assert_ne!(stamp(1, 0), stamp(1, 1));
    assert_eq!(
        format!("{:?}", stamp(1, 0)),
        "Stamp { at: DomainInstant(1), generation: Generation { epoch: 0, jump: 0 } }"
    );
}
