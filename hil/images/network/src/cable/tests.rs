use super::*;
use std::boxed::Box;
use std::vec::Vec;

fn cable() -> (Plug<Notify, Notify>, Plug<Notify, Notify>) {
    let (console, network) = Box::leak(Box::new(Cable::empty())).split();
    (console.here(), network.here())
}

/// A frame goes to its reader without a copy: it is read at the address it was written at, and
/// the place comes home empty.
#[test]
fn a_frame_is_read_where_it_was_written() {
    let (mut console, mut network) = cable();
    let written = {
        let place = console.out.vacant().unwrap();
        place.of(60).unwrap().fill(0x5A);
        core::ptr::from_ref(place)
    };
    console.out.send();
    let read = network.came.oldest().unwrap();
    assert_eq!(read.octets(), [0x5A; 60]);
    assert!(core::ptr::eq(read, written));
    network.came.done();
    assert!(network.came.oldest().is_none());
    // The other three go first, and then the one that came home.
    for _ in 0..3 {
        assert!(!core::ptr::eq(console.out.vacant().unwrap(), written));
        console.out.send();
    }
    let home = console.out.vacant().unwrap();
    assert!(core::ptr::eq(home, written) && home.octets().is_empty());
}

/// The writer has no place once the reader has them all, and frames come in their order.
#[test]
fn as_many_frames_are_under_way_as_there_are_places() {
    let (mut console, mut network) = cable();
    let mut cx = Context::from_waker(core::task::Waker::noop());
    let lengths = [1, 2, 3, 4];
    for length in lengths {
        assert!(network.out.poll_next(&mut cx).is_ready());
        network.out.vacant().unwrap().of(length).unwrap();
        network.out.send();
    }
    assert!(network.out.vacant().is_none());
    assert!(network.out.poll_next(&mut cx).is_pending());
    // Nothing is written, so nothing goes.
    network.out.send();
    let mut came = Vec::new();
    while let Some(frame) = console.came.oldest() {
        came.push(frame.octets().len());
        console.came.done();
    }
    assert_eq!(came, lengths);
    assert!(console.came.poll_oldest(&mut cx).is_pending());
    assert!(network.out.poll_next(&mut cx).is_ready());
    assert!(network.out.vacant().is_some());
}
