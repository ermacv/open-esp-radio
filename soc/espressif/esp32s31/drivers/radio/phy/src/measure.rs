//! Measure branch: what the PHY counts of itself, and what the host asks of it.
#![allow(
    missing_docs,
    clippy::all,
    clippy::pedantic,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "a measure branch"
)]

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

use oer_portable_time_contracts_settle::SettleCounter;

/// Eight stretches of four words (runs, least, most, sum, in steps of the counter), then what is asked, the
/// search's counts, the forced points and a registration's results.
pub static WORDS: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];

pub const PASS: usize = 0;
pub const PASS_CALIBRATES: usize = 1;
pub const CHANNEL: usize = 2;
pub const WAKE: usize = 3;
pub const SUPPLY: usize = 4;
pub const SUPPLY_BOUND: usize = 5;
pub const REGISTRATION: usize = 6;
pub const CLOSE: usize = 7;

/// One poll of the supply runs to its bound.
pub const ASK_BOUND: usize = 40;
/// A registration leaves the DAC scale's two writes out.
pub const ASK_NO_SCALE: usize = 41;
/// A search forces the points by hand behind it.
pub const ASK_POINTS: usize = 42;
/// The registration ends behind the next close.
pub const ASK_ANEW: usize = 43;
/// Registrations, and the reads of the last poll at its bound.
pub const REGISTRATIONS: usize = 44;
pub const BOUND_READS: usize = 45;
/// The channel of a registration, 0 the product's.
pub const ASK_CHANNEL: usize = 46;
/// Each pass calibrates while it is not zero.
pub const ASK_CALIBRATES: usize = 47;

/// Searches, the least and the most code forced (above 0x8000 of an i32), rounds, those that ran out.
pub const SEARCH: usize = 48;
pub const POINTS: usize = 64;
pub const RESULTS: usize = 160;

pub fn get(at: usize) -> u32 {
    WORDS[at].load(SeqCst)
}
pub fn set(at: usize, value: u32) {
    WORDS[at].store(value, SeqCst);
}
/// What was asked at `at`, once.
pub fn take(at: usize) -> bool {
    let asked = get(at) != 0;
    set(at, 0);
    asked
}

pub fn begins<K: SettleCounter + ?Sized>(
    counter: &K,
) -> oer_portable_values_counter::Reading<K::Counter> {
    counter.sample()
}
pub fn ends<K: SettleCounter + ?Sized>(
    counter: &K,
    kind: usize,
    begun: oer_portable_values_counter::Reading<K::Counter>,
) {
    let steps = counter.sample().since(begun).count();
    let at = kind * 4;
    let runs = get(at);
    set(at, runs + 1);
    set(
        at + 1,
        if runs == 0 {
            steps
        } else {
            steps.min(get(at + 1))
        },
    );
    set(at + 2, steps.max(get(at + 2)));
    set(at + 3, get(at + 3).wrapping_add(steps));
}

/// The code that a search forces.
pub fn code(code: i16) {
    let biased = (i32::from(code) + 0x8000) as u32;
    let first = get(SEARCH + 5) == 0;
    set(SEARCH + 5, 1);
    set(
        SEARCH + 1,
        if first {
            biased
        } else {
            biased.min(get(SEARCH + 1))
        },
    );
    set(
        SEARCH + 2,
        if first {
            biased
        } else {
            biased.max(get(SEARCH + 2))
        },
    );
}
pub fn searched(rounds: u8, limited: bool) {
    set(SEARCH, get(SEARCH) + 1);
    set(SEARCH + 3, get(SEARCH + 3) + u32::from(rounds));
    set(SEARCH + 4, get(SEARCH + 4) + u32::from(limited));
}

pub fn results(now: &crate::PhyCalibrationSnapshot) {
    let mut at = RESULTS;
    let mut put = |value: u32| {
        set(at, value);
        at += 1;
    };
    put(now.common.rc_result.get().into());
    put(matches!(
        now.wifi.rx_saturation,
        crate::rx::saturation::RxSaturation::Detected
    )
    .into());
    for row in now.wifi.tx_dco {
        for code in [row.a_first, row.b_first, row.a_second, row.b_second] {
            put(code.get().into());
        }
    }
    for code in now.wifi.tx_reference_codes.signed() {
        put(code as u16 as u32);
    }
    for code in now.wifi.tx_capacitance.codes() {
        put(code.into());
    }
    let curve = now.wifi.tx_power_curve;
    for point in [curve.channel_1, curve.channel_6, curve.channel_11] {
        put(point.get() as u8 as u32);
    }
    for pair in now.wifi.wifi_index_dc {
        put(u32::from(pair.i.get()) | u32::from(pair.q.get()) << 16);
    }
    for pair in now.wifi.shared_index_dc {
        put(u32::from(pair.i.get()) | u32::from(pair.q.get()) << 16);
    }
}
