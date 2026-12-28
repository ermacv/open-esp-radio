//! The cases, and what they say to the evaluator: each is a call of a function by its name.

use oer_protocols_ieee80211_contracts_lower_mac::{Running, TransmitGate};

use crate::port::ChipPort;

/// The product's access point's.
const CLIENTS: usize = 15;
pub(crate) const PEERS: usize = CLIENTS + 1;
pub(crate) const OWN: [u8; 6] = [2, 0, 0, 0, 0, 1];
/// The other interface's, which nobody has here.
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 3];

/// The count begins and ends here: 1 a frame's begin, 2 its end. The evaluator reads the number.
#[inline(never)]
pub(crate) fn mark(of: u32) {
    core::hint::black_box(of);
}

/// The case to run. The evaluator answers in its place.
#[inline(never)]
pub(crate) fn chosen() -> u32 {
    core::hint::black_box(0)
}

/// The case is over. The evaluator ends here.
#[inline(never)]
pub(crate) fn over() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

pub(crate) fn run<'id, D>(
    port: &mut ChipPort<'_, 'id>,
    (_data, _gate): (D, TransmitGate<'id>),
    _running: Running<'id>,
) -> ! {
    let _case = chosen();
    mark(1);
    let _ = port;
    mark(2);
    over()
}

#[inline(never)]
fn started() {
    core::hint::black_box(());
}

// USED-BY: `oer-tools-test-passes-count` reads both tables from the ELF by their names.
#[used]
static CASES: [fn(); 1] = [started];
/// The frames of each case between two marks.
// USED-BY: `oer-tools-test-passes-count`, as the table above.
#[used]
static FRAMES: [u32; 1] = [1];
