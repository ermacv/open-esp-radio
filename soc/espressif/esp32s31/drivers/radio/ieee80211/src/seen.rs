//! A branch of measurement: what the receiver says of the sealed frames, read and cleared by parts of 32 words.

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, Ordering::SeqCst};

pub const WORDS: usize = 32;
const HEAD: usize = 56;

struct State {
    frames: AtomicU32,
    sum: AtomicI32,
    weakest: AtomicI32,
    strongest: AtomicI32,
    noise: AtomicI32,
    least: [AtomicU8; HEAD],
    most: [AtomicU8; HEAD],
    last: [AtomicU8; HEAD],
    asked: AtomicBool,
    mac: [AtomicU32; WORDS],
    phy: [AtomicU32; 3 * WORDS],
    /// One frame of eight is looked at.
    turn: AtomicU32,
}

oer_soc_espressif_family_contracts_layout::uncached_static! {
    static STATE: State = State {
        frames: AtomicU32::new(0),
        sum: AtomicI32::new(0),
        weakest: AtomicI32::new(127),
        strongest: AtomicI32::new(-128),
        noise: AtomicI32::new(0),
        least: [const { AtomicU8::new(255) }; HEAD],
        most: [const { AtomicU8::new(0) }; HEAD],
        last: [const { AtomicU8::new(0) }; HEAD],
        asked: AtomicBool::new(false),
        mac: [const { AtomicU32::new(0) }; WORDS],
        phy: [const { AtomicU32::new(0) }; 3 * WORDS],
        turn: AtomicU32::new(0),
    }, shared, in "seen";
}

pub fn phy(words: impl Iterator<Item = u32>) {
    let state = STATE.shared();
    for (word, place) in words.zip(&state.phy) {
        place.store(word, SeqCst);
    }
}

pub(crate) fn frame(head: &[u8; HEAD], noise: i8) {
    let state = STATE.shared();
    let turn = state.turn.fetch_add(1, SeqCst);
    if turn & 7 != 0 {
        return;
    }
    let [rssi, ..] = *head;
    let rssi = i32::from(rssi.cast_signed());
    state.frames.fetch_add(1, SeqCst);
    state.sum.fetch_add(rssi, SeqCst);
    state.weakest.fetch_min(rssi, SeqCst);
    state.strongest.fetch_max(rssi, SeqCst);
    if turn & 63 != 0 {
        return;
    }
    state.noise.store(noise.into(), SeqCst);
    for (((byte, least), most), last) in head
        .iter()
        .zip(&state.least)
        .zip(&state.most)
        .zip(&state.last)
    {
        least.fetch_min(*byte, SeqCst);
        most.fetch_max(*byte, SeqCst);
        last.store(*byte, SeqCst);
    }
}

/// Whether the MAC's counts are wanted: `with` gives them, in their order.
pub(crate) fn counts(with: impl FnOnce() -> [u32; WORDS]) {
    let state = STATE.shared();
    if state.asked.swap(false, SeqCst) {
        for (word, place) in with().into_iter().zip(&state.mac) {
            place.store(word, SeqCst);
        }
    }
}

/// Part 0 has the levels, 1 to 3 the least, the most and the last octets of the headers, 4 the MAC's counts as the last
/// question of part 4 found them, 5 to 7 the PHY's. Part 0 clears itself and 1 and 2, as it is read.
pub fn part(part: u8) -> [u32; WORDS] {
    let state = STATE.shared();
    let mut words = [0; WORDS];
    let octets = |of: &[AtomicU8; HEAD], words: &mut [u32; WORDS]| {
        for (four, word) in of.chunks(4).zip(words) {
            *word = four
                .iter()
                .fold(0, |all, one| all << 8 | u32::from(one.load(SeqCst)));
        }
    };
    match part {
        0 => {
            let [a, b, c, d, e, ..] = &mut words;
            *a = state.frames.swap(0, SeqCst);
            *b = state.sum.swap(0, SeqCst).cast_unsigned();
            *c = state.weakest.swap(127, SeqCst).cast_unsigned();
            *d = state.strongest.swap(-128, SeqCst).cast_unsigned();
            *e = state.noise.load(SeqCst).cast_unsigned();
            for (least, most) in state.least.iter().zip(&state.most) {
                least.store(255, SeqCst);
                most.store(0, SeqCst);
            }
        }
        1 => octets(&state.least, &mut words),
        2 => octets(&state.most, &mut words),
        3 => octets(&state.last, &mut words),
        4 => {
            for (word, place) in words.iter_mut().zip(&state.mac) {
                *word = place.load(SeqCst);
            }
            state.asked.store(true, SeqCst);
        }
        _ => {
            let from = usize::from(part.saturating_sub(5)).saturating_mul(WORDS);
            for (word, place) in words.iter_mut().zip(state.phy.iter().skip(from)) {
                *word = place.load(SeqCst);
            }
        }
    }
    words
}
