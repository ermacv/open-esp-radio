use core::task::Waker;

use super::*;
use crate::cable::{Cable, DEPTH};

/// Writes a frame of `octets`, behind which `more` waits.
fn writes(octets: usize, more: More) -> impl FnOnce(&mut Slot<'_>) -> Answer {
    move |slot| Answer::Written {
        frame: slot.filled(octets).expect("it fits"),
        more,
    }
}

/// A place is lent for what was raised and for nothing else; one that is not sent is lent again;
/// and the port wakes its network for a place only while something waits.
#[test]
fn a_place_is_lent_for_what_was_raised() {
    let cable: &'static mut Cable = Box::leak(Box::new(Cable::empty()));
    let (console, network) = cable.split();
    let (mut console, mut port) = (console.here(), HostPort::new(network.here()));
    let cx = &mut Context::from_waker(Waker::noop());
    let nothing = |_: &mut Slot<'_>| -> Answer { panic!("nothing was raised") };

    assert_eq!(port.lend(nothing), Lent::None);
    assert!(port.register(cx).is_pending(), "an idle port wakes nobody");
    port.raise();
    assert!(port.register(cx).is_ready());
    assert_eq!(port.lend(|_| Answer::Unused), Lent::One);
    assert_eq!(port.lend(nothing), Lent::None, "it was lent once");

    port.raise();
    for sent in 1..=DEPTH {
        assert_eq!(port.lend(writes(sent, More::Yes)), Lent::One);
    }
    assert_eq!(
        port.lend(nothing),
        Lent::None,
        "the console has every place"
    );
    assert!(port.register(cx).is_pending());
    assert_eq!(
        console.came.oldest().map(|frame| frame.octets().len()),
        Some(1)
    );
    console.came.done();
    assert!(port.register(cx).is_ready(), "what was raised still waits");
    assert_eq!(port.lend(writes(9, More::No)), Lent::One);
    assert_eq!(port.lend(nothing), Lent::None);
}
