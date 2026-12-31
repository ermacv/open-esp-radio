//! The power glitch's detector, set as the vendor's loader sets it, and its analog bytes moved one at a time.
//! A measurement: raw words, for no owner of ours has them.

use oer_hil_services_last_boot::{Move, Stands};

const SIDE: usize = 0x2070_4208;
const RESETS: usize = 0x2070_2018;
const FORCED: usize = 0x2070_201c;
const GATE: usize = 0x2010_f018;
const SELECT: usize = 0x2010_9c04;
const HOSTS: usize = 0x2010_f820;
const MASK: usize = 0x2010_f81c;
const HOST_0: usize = 0x2010_f800;
const BLOCK: u32 = 0x69;

fn rd(a: usize) -> u32 {
    // SAFETY: one of the registers above, aligned.
    unsafe { core::ptr::with_exposed_provenance::<u32>(a).read_volatile() }
}
fn wr(a: usize, v: u32) {
    // SAFETY: as `rd`'s; no owner of this image uses these words: it has no radio.
    unsafe { core::ptr::with_exposed_provenance_mut::<u32>(a).write_volatile(v) }
}
fn field(a: usize, clear: u32, set: u32) {
    wr(a, (rd(a) & !clear) | set);
}
fn done() -> bool {
    (0..100_000).any(|_| rd(HOST_0) >> 25 & 1 == 0)
}
/// Bit 8 is set where the bus did not end.
fn byte(index: u32) -> u16 {
    wr(MASK, !(1_u32 << 11) & 0xff_ffff);
    let idle = done();
    wr(HOST_0, BLOCK | index << 8);
    let ended = done();
    u16::from((rd(HOST_0) >> 16).to_le_bytes()[0]) | u16::from(!(idle && ended)) << 8
}
fn put(index: u32, value: u8) {
    let _ = done();
    wr(
        HOST_0,
        BLOCK | index << 8 | u32::from(value) << 16 | 1 << 24,
    );
    let _ = done();
}
fn bus() {
    field(GATE, 0, 1 << 2);
    field(SELECT, 0, 1 << 12);
    field(HOSTS, 0, 1 << 13);
}

pub fn stands() -> Stands {
    bus();
    Stands {
        side: rd(SIDE),
        resets: rd(RESETS),
        forced: rd(FORCED),
        range: byte(6),
        control: byte(10),
        low: byte(11),
        high: byte(12),
    }
}

pub fn make(step: Move) {
    bus();
    match step {
        Move::AsTheLoader => {
            field(SIDE, 0, 1 << 31);
            field(SIDE, 0, 1 << 30);
            for bit in [0, 2, 3] {
                let was = byte(10).to_le_bytes()[0];
                put(10, was & !(1 << bit));
            }
            field(FORCED, 0xf << 2, 0);
            field(RESETS, 0x3f << 26, 0xf << 26);
        }
        Move::Resets(mask) => field(RESETS, 0x3f << 26, u32::from(mask & 0x3f) << 26),
        Move::Byte(index, value) => put(index.into(), value),
    }
}
