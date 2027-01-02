extern crate std;

use oer_portable_memory_placement::{OfOneTest, Own, Program};
use std::vec::Vec;

use super::*;

pub(super) struct Window;

impl DmaWindow for Window {
    const RANGE: core::ops::Range<u32> = 0x4000_0000..0x4010_0000;
}

/// The tests' own placement: a static of the test's image, never published.
macro_rules! test_static {
    (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
        // SAFETY: the test publishes no address of it to any hardware.
        static $name: DmaStatic<$right, $ty> = unsafe { DmaStatic::placed() };
    };
}

oer_portable_memory_placement::own_series! { pub(super) OfRx; pub(super) OfLn; OfTx; OfFl; OfIn; OfDe; OfTw; pub(super) OfWh; }

/// The tests' brands. In this crate the macro's own expansion is linted;
/// in another crate it is not.
#[expect(unsafe_code, reason = "this crate's own expansion of `arena!`")]
mod brands {
    use super::{DmaStatic, OfDe, OfFl, OfIn, OfLn, OfRx, OfTw, OfTx, OfWh, Own, Window};

    crate::arena! {
        pub(in crate::arena) Rx: window Window, count 40, size 64, floor 8,
            placed by test_static in ".dma.bss.test_rx", for Own<OfRx>;
    }

    crate::arena! {
        pub(in crate::arena) Ln: window Window, count 3, size 32, floor 8,
            placed by test_static in ".dma.bss.test_loan", for Own<OfLn>;
    }

    crate::arena! {
        pub(in crate::arena) Wh: window Window, count 3, size 32, floor 8,
            placed by test_static in ".dma.bss.test_whole", for Own<OfWh>;
    }

    crate::arena! {
        pub(super) Tx: window Window, count 3, size 16, floor 0,
            placed by test_static in ".dma.bss.test_tx", for Own<OfTx>;
    }

    crate::arena! {
        pub(super) Fl: window Window, count 3, size 32, floor 16,
            placed by test_static in ".dma.bss.test_floor", for Own<OfFl>;
    }

    crate::arena! {
        pub(super) In: window Window, count 3, size 16, floor 0,
            placed by test_static in ".dma.bss.test_inspect", for Own<OfIn>;
    }

    crate::arena! {
        pub(super) De: window Window, count 3, size 16, floor 0,
            placed by test_static in ".dma.bss.test_device", for Own<OfDe>;
    }

    crate::arena! {
        pub(super) Tw: window Window, count 6, size 16, floor 0,
            placed by test_static in ".dma.bss.test_two", for Own<OfTw>;
    }
}
pub(super) use brands::Rx;
use brands::{De, Fl, In, Tw, Tx};
#[cfg(not(feature = "loom"))]
pub(super) use brands::{Ln, Wh};

/// Where the host model places each storage.
const BASE: u32 = crate::placed::host_base::<Window>();

fn release<B: Brand>(lent: BufferIndex<B>, start: usize, len: usize) -> Released<B> {
    #[expect(unsafe_code, reason = "the test is the hardware")]
    // SAFETY: no hardware touches the model's buffers.
    unsafe {
        Released::assume(lent, Span::new(start, len).expect("within the buffer"))
    }
}

// One test holds each place: a brand's right comes once.
#[test]
fn custody_moves_from_the_cpu_to_the_hardware_and_back_by_a_release() {
    let (arena, fresh) = Arena::<Rx, { 40 * 64 }>::claim(Own::right());
    let (first, left) = fresh.first::<3>();
    let mut handles: Vec<_> = first.into_iter().chain(left).collect();
    let each: Vec<_> = handles.iter().map(|handle| handle.index).collect();
    assert_eq!(each, (0..40).collect::<Vec<_>>(), "every buffer once");
    assert!(handles.iter().all(|handle| handle.span() == Span::FULL));
    assert_eq!((Span::<Rx>::FULL.start(), Span::<Rx>::FULL.len()), (8, 56));

    // Each handle's bytes are its own CPU region.
    for (value, handle) in handles.iter_mut().enumerate() {
        arena.bytes_mut(handle).fill(value as u8);
    }
    for (value, handle) in handles.iter().enumerate() {
        assert!(arena.bytes(handle).iter().all(|&byte| byte == value as u8));
    }

    // Lending gives the buffer's first byte, below the floor included.
    let third = handles.remove(3);
    let (lent, address) = arena.lend(third);
    assert_eq!(address.get(), BASE + 3 * 64);

    // The hardware writes its metadata and a unit; the release names where
    // the unit begins and how long it is, and the handle gives exactly that.
    let written: [u8; 64] = core::array::from_fn(|offset| 0xA0 | (offset as u8 & 0xF));
    assert_eq!(arena.device().write(address, &written), Ok(()));
    let handle = arena.reclaim(release(lent, 12, 5));
    assert_eq!((handle.span().start(), handle.span().len()), (12, 5));
    assert_eq!(arena.bytes(&handle), &[0xAC, 0xAD, 0xAE, 0xAF, 0xA0]);
}

#[test]
fn a_brand_without_shared_bytes_gives_its_whole_buffer() {
    let (arena, fresh) = Arena::<Tx, { 3 * 16 }>::claim(Own::right());
    let mut handles: Vec<_> = fresh.into_iter().collect();
    assert_eq!(handles.len(), 3);
    let mut last = handles.pop().expect("three");
    assert_eq!(last.index, 2);
    assert_eq!(arena.bytes_mut(&mut last).len(), 16);
    arena.bytes_mut(&mut last)[3] = 0x5A;
    assert_eq!(arena.bytes(&last).get(3), Some(&0x5A));
    let (lent, address) = arena.lend(last);
    assert_eq!(address.get(), BASE + 2 * 16);
    let back = arena.reclaim(release(lent, 0, 16));
    assert_eq!(arena.bytes(&back).len(), 16);
    assert_eq!(handles.len(), 2);
}

macro_rules! geometry {
    ($name:ident: $count:expr, $size:expr, $floor:expr) => {
        enum $name {}
        impl Brand for $name {
            type Window = Window;
            const COUNT: usize = $count;
            const SIZE: usize = $size;
            const FLOOR: usize = $floor;
            type Place = ArenaPlace<Self, 0>;
            type Right = Program;
            const PLACE: &'static DmaStatic<Self::Right, Self::Place> = {
                #[expect(unsafe_code, reason = "a place of no bytes")]
                static NONE: DmaStatic<Program, ArenaPlace<$name, 0>> =
                    // SAFETY: the static has no byte an address could name.
                    unsafe { DmaStatic::placed() };
                &NONE
            };
        }
    };
}

geometry!(Most: MAX_BUFFERS, 65_532, 0);
geometry!(OneWord: 3, 16, 0);
geometry!(TooMany: MAX_BUFFERS + 1, 4, 0);
geometry!(NoBuffer: 0, 4, 0);
geometry!(Highest: 1, 65_532, 65_531);
geometry!(TooWide: 1, 65_536, 0);
geometry!(OddSize: 1, 6, 0);
geometry!(NoBytes: 1, 8, 8);
geometry!(Overflowing: 2, usize::MAX, 0);

#[test]
fn the_geometry_is_refused_exactly_at_its_bounds() {
    assert_eq!(geometry_refusal::<Most, { MAX_BUFFERS * 65_532 }>(), None);
    assert_eq!(geometry_refusal::<Highest, 65_532>(), None);
    assert_eq!(geometry_refusal::<Rx, { 40 * 64 }>(), None);
    let buffers = Some("an arena has 1 to MAX_BUFFERS buffers");
    assert_eq!(
        geometry_refusal::<TooMany, { (MAX_BUFFERS + 1) * 4 }>(),
        buffers
    );
    assert_eq!(geometry_refusal::<NoBuffer, 0>(), buffers);
    let place = Some("an arena's place is COUNT buffers of SIZE bytes");
    assert_eq!(geometry_refusal::<Rx, { 40 * 64 + 4 }>(), place);
    assert_eq!(geometry_refusal::<Overflowing, 0>(), place);
    let buffer = Some("a buffer is at most 65 535 bytes, in words");
    assert_eq!(geometry_refusal::<TooWide, 65_536>(), buffer);
    assert_eq!(geometry_refusal::<OddSize, 6>(), buffer);
    assert_eq!(
        geometry_refusal::<NoBytes, 8>(),
        Some("a buffer has bytes above its floor")
    );
}

#[test]
fn a_span_lies_between_the_floor_and_the_buffer_end() {
    // Rx: floor 8, size 64.
    assert_eq!(Span::<Rx>::new(8, 56), Some(Span::FULL));
    assert_eq!(
        Span::<Rx>::new(64, 0).map(|span| (span.start(), span.len())),
        Some((64, 0))
    );
    assert!(Span::<Rx>::new(64, 0).is_some_and(Span::is_empty));
    assert!(!Span::<Rx>::FULL.is_empty());
    assert_eq!(Span::<Rx>::new(7, 1), None, "below the floor");
    assert_eq!(Span::<Rx>::new(8, 57), None, "past the buffer");
    assert_eq!(Span::<Rx>::new(60, 5), None, "past the buffer");
    assert_eq!(Span::<Rx>::new(usize::MAX, 1), None, "an overflowing end");
    assert_eq!(
        Span::<Rx>::fixed::<20, 30>(),
        Span::new(20, 30).expect("fits")
    );
    assert_eq!(Span::<Tx>::new(0, 16), Some(Span::FULL));
    assert_ne!(Span::<Rx>::new(8, 1), Span::new(8, 2), "another end");
    assert_ne!(Span::<Rx>::new(8, 1), Span::new(9, 1), "another start");
    assert_eq!(
        std::format!("{:?}", Span::<OneWord>::fixed::<4, 8>()),
        "Span(4, 12)"
    );
}

// The floor brand's own place.
#[test]
fn a_held_buffer_s_floor_copies_out_exactly_its_bytes_below_the_floor() {
    let (arena, fresh) = Arena::<Fl, { 3 * 32 }>::claim(Own::right());
    let mut handles: Vec<_> = fresh.into_iter().collect();
    // The hardware's header in each buffer: buffer `b`'s byte `k` is
    // `b * 64 + k`, below the floor and above it.
    let handles_back = handles.drain(..).enumerate().map(|(buffer, handle)| {
        let (lent, address) = arena.lend(handle);
        let written: [u8; 32] = core::array::from_fn(|k| (buffer * 64 + k) as u8);
        assert_eq!(arena.device().write(address, &written), Ok(()));
        arena.reclaim(release(lent, 16, 16))
    });
    let mut handles: Vec<_> = handles_back.collect();
    let middle = handles.remove(1);
    let copy: [u8; 16] = arena.floor(&middle).copy();
    assert_eq!(
        copy,
        core::array::from_fn(|k| (64 + k) as u8),
        "from byte 0, all 16"
    );
    // It may go on above the floor, whose bytes the handle's holder reads too.
    let further: [u8; 20] = arena.floor(&middle).copy();
    assert_eq!(further, core::array::from_fn(|k| (64 + k) as u8));
    // The handle's own bytes still begin at the floor.
    assert_eq!(arena.bytes(&middle).first(), Some(&(64 + 16)));
    let last = handles.pop().expect("the third");
    let copy: [u8; 16] = arena.floor(&last).copy();
    assert_eq!(copy, core::array::from_fn(|k| (128 + k) as u8));
}

// The `In` brand's place: a borrowed release over a buffer the test lends
// and, as the hardware, writes.
#[test]
fn a_borrowed_release_reads_the_lent_buffer_s_bytes_in_place() {
    let (arena, fresh) = Arena::<In, { 3 * 16 }>::claim(Own::right());
    let mut handles: Vec<_> = fresh.into_iter().collect();
    let second = handles.remove(1);
    let (lent, at) = arena.lend(second);
    let written: [u8; 16] = core::array::from_fn(|offset| offset as u8 + 1);
    assert_eq!(arena.device().write(at, &written), Ok(()));
    #[expect(unsafe_code, reason = "the test is the hardware, which is done")]
    // SAFETY: no hardware touches the model's buffers.
    let quiet = unsafe { Quiet::assume(&lent, Span::new(4, 8).expect("within the buffer")) };
    let bytes = arena.inspect(&quiet, |handle| {
        // The hardware stands off for as long as anybody reads, a second reader within the first
        // too.
        arena.inspect(&quiet, |_| ());
        assert_eq!(arena.device().write(at, &[0]), Err(Refused::NotLent));
        arena.bytes(handle).to_vec()
    });
    assert_eq!(arena.device().write(at, &[1]), Ok(()), "lent as before");
    assert_eq!(
        bytes,
        (5..13).collect::<Vec<u8>>(),
        "the lent buffer's own bytes, its span"
    );
    // The buffer is still lent: its release gives it back.
    let handle = arena.reclaim(release(lent, 0, 16));
    assert_eq!(arena.bytes(&handle), &(1..17).collect::<Vec<u8>>()[..]);
}

// The `De` brand's place: the hardware's way to the buffers.
#[test]
fn the_hardware_has_the_lent_buffers_alone_by_their_addresses() {
    const AT: u32 = 0x4000_8000;
    let (arena, fresh) = Arena::<De, { 3 * 16 }>::claim_at(Own::right(), AT);
    let device = arena.device();
    let mut handles: Vec<_> = fresh.into_iter().collect();
    let model = |inside: u32| DmaWindowAddress::model(AT + inside);
    assert_eq!(
        device.write(model(16), &[1]),
        Err(Refused::NotLent),
        "a buffer nobody lent"
    );
    let (lent, address) = arena.lend(handles.remove(1));
    assert_eq!(address, model(16), "where the test says that the place is");
    assert_eq!(device.write(model(20), &[7; 12]), Ok(()), "to its end");
    let mut read = [0; 2];
    assert_eq!(device.read(model(19), &mut read), Ok(()));
    assert_eq!(read, [0, 7]);
    // One buffer at a time, and the place's alone.
    assert_eq!(device.write(model(20), &[8; 13]), Err(Refused::Outside));
    assert_eq!(device.read(model(3 * 16), &mut read), Err(Refused::Outside));
    let before = DmaWindowAddress::model(AT - 1);
    assert_eq!(device.write(before, &[8]), Err(Refused::Outside));
    // Of its neighbours nothing was lent.
    assert_eq!(device.write(model(0), &[8]), Err(Refused::NotLent));
    assert_eq!(device.write(model(32), &[8]), Err(Refused::NotLent));
    let handle = arena.reclaim(release(lent, 0, 16));
    assert_eq!(
        device.write(model(16), &[9]),
        Err(Refused::NotLent),
        "it was taken back"
    );
    assert_eq!(arena.bytes(&handle)[..5], [0, 0, 0, 0, 7]);
}

/// Two divisions of the fresh handles and what is left are every buffer once, in the order of the arena.
#[test]
fn two_firsts_and_the_rest_are_every_buffer_once() {
    let (_, fresh) = Arena::<Tw, { 6 * 16 }>::claim(Own::right());
    let (first, second, left) = fresh.first_two::<2, 3>();
    assert_eq!(first.each_ref().map(|handle| handle.index), [0, 1]);
    let all: Vec<_> = first.into_iter().chain(second).chain(left).collect();
    let each: Vec<_> = all.iter().map(|handle| handle.index).collect();
    assert_eq!(each, (0..6).collect::<Vec<_>>());
}
