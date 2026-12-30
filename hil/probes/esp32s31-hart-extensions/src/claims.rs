//! MEASURE (770/18), not for main: what a line shows that was claimed unread, how long the command takes at the most, and
//! what a claim is worth by the length of a text. Hart 0 does it all, and hart 1 misses beside it where it is asked to.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use oer_hil_services_hart_extensions::Window;
use oer_portable_machine_riscv::{cycle32, interrupt_free};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;

const LINES: usize = 4096;
#[repr(C, align(64))]
struct Line([AtomicU32; 16]);
static WALKED: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
static BESIDE: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
/// What hart 1 walks.
static OTHER: [Line; LINES] = [const { Line([const { AtomicU32::new(0) }; 16]) }; LINES];
const TEXT_LINES: usize = 23;
/// A text and a line on each side of it.
const PLACE: usize = TEXT_LINES + 1;
const PLACES: usize = 170;
oer_soc_espressif_family_platform_runtime::placed_static! {
    static FROM: [AtomicU32; 368] = [const { AtomicU32::new(0) }; 368], in critical_data "measure_from";
    /// What hart 1 does: 0 nothing, 1 loads that miss, 2 loads and stores that miss.
    static HART_1: AtomicU32 = AtomicU32::new(0), in critical_data "measure_hart1";
}

/// Hart 1's part, called in its loop.
pub(crate) fn beside() {
    let what = HART_1.load(Relaxed);
    if what == 0 {
        return;
    }
    let mut sum = 0_u32;
    for line in core::hint::black_box(&OTHER) {
        sum = sum.wrapping_add(line.0[0].load(Relaxed));
        if what == 2 {
            line.0[1].store(sum, Relaxed);
        }
    }
    core::hint::black_box(sum);
}

/// The cache holds lines of [`BESIDE`] alone.
fn evict() {
    let mut sum = 0_u32;
    for _ in 0..10 {
        for line in core::hint::black_box(&BESIDE) {
            sum = (sum ^ line.0[0].load(Relaxed)).wrapping_mul(3);
        }
    }
    core::hint::black_box(sum);
}

fn mark(of: &[Line], tag: u32) {
    for (n, line) in of.iter().enumerate() {
        for (k, word) in line.0.iter().enumerate() {
            word.store(tag | (n * 16 + k) as u32, Relaxed);
        }
    }
}

/// Whose each word of `lines` is: as it stood in the memory, the memory's of another place, what the cache held of
/// [`BESIDE`], zero, any other. And the first of the last two kinds.
fn whose(lines: &[Line], first: usize, from: usize) -> [u32; 7] {
    let mut seen = [0; 7];
    for (n, line) in lines.iter().enumerate() {
        for (k, word) in line.0.iter().enumerate().skip(from) {
            let word = word.load(Relaxed);
            let own = 0xa000_0000 | ((first + n) * 16 + k) as u32;
            let at = match word {
                word if word == own => 0,
                word if word >> 28 == 0xa => 1,
                word if word >> 28 == 0xb => {
                    if seen[5] == 0 {
                        seen[5] = word;
                    }
                    2
                }
                0 => 3,
                word => {
                    if seen[6] == 0 {
                        seen[6] = word;
                    }
                    4
                }
            };
            seen[at] += 1;
        }
    }
    seen
}

#[inline(always)]
fn claim(cache: &mut L1Cache, lines: &[Line]) -> (u32, bool) {
    let address = lines.as_ptr().addr() as u32;
    match cache.claim_unread(address, lines.len() as u32 * 64) {
        (Some(polls), early) => (polls, early),
        // It may claim a line behind the text: nothing is written, and the image ends.
        (None, _) => panic!("a claim did not end"),
    }
}

#[inline(never)]
fn copy(lines: &[Line]) {
    for (line, from) in lines.iter().zip(FROM.chunks_exact(16)) {
        for (to, from) in line.0.iter().zip(from) {
            to.store(from.load(Relaxed), Relaxed);
        }
    }
}

#[inline(never)]
fn fill(lines: &[Line], with: u32) {
    for line in lines {
        for to in &line.0 {
            to.store(with, Relaxed);
        }
    }
}

/// What a claimed line shows: 0 read at once; 1 thrown out unwritten and read again from the memory; 2 its first word
/// written, thrown out, the rest read again.
fn shows(cache: &mut L1Cache, how: u8) -> [u32; 16] {
    let first = 100;
    let lines = &WALKED[first..first + TEXT_LINES];
    mark(&WALKED, 0xa000_0000);
    mark(&BESIDE, 0xb000_0000);
    evict();
    let seen = interrupt_free(|| {
        claim(cache, lines);
        match how {
            0 => whose(lines, first, 0),
            1 => {
                evict();
                whose(lines, first, 0)
            }
            _ => {
                for line in lines {
                    line.0[0].store(0xc000_0000, Relaxed);
                }
                evict();
                whose(lines, first, 1)
            }
        }
    });
    let beside = whose(core::slice::from_ref(&WALKED[first - 1]), first - 1, 0)[0]
        + whose(
            core::slice::from_ref(&WALKED[first + TEXT_LINES]),
            first + TEXT_LINES,
            0,
        )[0];
    let mut out = [0; 16];
    out[..7].copy_from_slice(&seen);
    out[7] = beside;
    out[8] = lines.as_ptr().addr() as u32;
    out[9] = BESIDE.as_ptr().addr() as u32;
    out
}

/// What is shown over all places, sixteen rounds, the cache full of lines that were written and not yet stored: the words
/// that are zero, and all others by their kind.
fn everywhere(cache: &mut L1Cache) -> [u32; 16] {
    let mut out = [0_u32; 16];
    for round in 0..16_u32 {
        mark(&WALKED, 0xa000_0000);
        evict();
        for place in 0..PLACES {
            // Written, and in the cache: the ones that the claim throws out.
            let at = (place * 24 + round as usize * 7) % (LINES - 48);
            mark_beside(at);
            let first = place * PLACE + 1;
            let lines = &WALKED[first..first + TEXT_LINES];
            let seen = interrupt_free(|| {
                claim(cache, lines);
                whose(lines, first, 0)
            });
            for (out, seen) in out.iter_mut().zip(seen) {
                *out = if seen >> 28 == 0xb {
                    seen
                } else {
                    out.wrapping_add(seen)
                };
            }
            out[8] += 1;
        }
    }
    out
}

fn mark_beside(at: usize) {
    for (n, line) in BESIDE[at..at + 48].iter().enumerate() {
        for (k, word) in line.0.iter().enumerate() {
            word.store(0xb000_0000 | ((at + n) * 16 + k) as u32, Relaxed);
        }
    }
}

/// Some four thousand texts, each into a place that was not in the cache, claimed and copied: the command's time and what
/// lies in the memory behind it.
fn many(cache: &mut L1Cache, claims: bool) -> [u32; 16] {
    let (mut commands, mut least, mut most, mut all, mut early) = (0, u32::MAX, 0, 0_u32, 0);
    let (mut wrong, mut sides, mut most_whole) = (0, 0, 0);
    let mut above = [0_u32; 4];
    let mut all_whole = 0_u64;
    for round in 1..=24_u32 {
        for (k, word) in FROM.iter().enumerate() {
            word.store((k as u32).wrapping_mul(0x0101_0101) ^ round, Relaxed);
        }
        for place in 0..=PLACES {
            for word in &WALKED[place * PLACE].0 {
                word.store(0x5a5a_5a5a, Relaxed);
            }
        }
        for place in 0..PLACES {
            let first = place * PLACE + 1;
            let lines = &WALKED[first..first + TEXT_LINES];
            let (took, whole, at_once) = interrupt_free(|| {
                let begun = cycle32();
                let at_once = claims && claim(cache, lines).1;
                let took = cycle32().since(begun).count();
                copy(lines);
                (took, cycle32().since(begun).count(), at_once)
            });
            commands += 1;
            least = least.min(took);
            most = most.max(took);
            most_whole = most_whole.max(whole);
            all = all.wrapping_add(took);
            all_whole += u64::from(whole);
            early += u32::from(at_once);
            for (above, limit) in above.iter_mut().zip([500, 1_000, 2_000, 6_400]) {
                *above += u32::from(took > limit);
            }
        }
        evict();
        for place in 0..PLACES {
            let first = place * PLACE + 1;
            for (line, from) in WALKED[first..first + TEXT_LINES]
                .iter()
                .zip(FROM.chunks_exact(16))
            {
                for (is, from) in line.0.iter().zip(from) {
                    wrong += u32::from(is.load(Relaxed) != from.load(Relaxed));
                }
            }
        }
        for place in 0..=PLACES {
            for word in &WALKED[place * PLACE].0 {
                sides += u32::from(word.load(Relaxed) != 0x5a5a_5a5a);
            }
        }
    }
    [
        commands,
        least,
        all / commands,
        most,
        early,
        wrong,
        sides,
        most_whole,
        above[0],
        above[1],
        above[2],
        above[3],
        (all_whole / u64::from(commands)) as u32,
        0,
        0,
        0,
    ]
}

/// Texts of so many lines into cold places: claimed and copied, and copied alone; the mean of 64 each.
fn by_length(cache: &mut L1Cache) -> [u32; 16] {
    let mut out = [0; 16];
    for (at, lines) in [1_usize, 2, 4, 8, 16, 22, 23].into_iter().enumerate() {
        for claims in [true, false] {
            let mut all = 0;
            for place in 0..65 {
                let first = place * PLACE + 1;
                let lines = &WALKED[first..first + lines];
                if place % 8 == 0 {
                    evict();
                }
                let took = interrupt_free(|| {
                    let begun = cycle32();
                    if claims {
                        claim(cache, lines);
                    }
                    copy(lines);
                    cycle32().since(begun).count()
                });
                // The first brings the code.
                all += if place == 0 { 0 } else { took };
            }
            out[2 * at + usize::from(!claims)] = all / 64;
        }
    }
    out
}

/// A whole text by `fill`, cold and claimed first, and by copy: the mean of 64 each.
fn by_form(cache: &mut L1Cache) -> [u32; 16] {
    let mut out = [0; 16];
    for form in 0..6 {
        let mut all = 0;
        for place in 0..65 {
            let first = place * PLACE + 1;
            let lines = &WALKED[first..first + TEXT_LINES];
            if place % 8 == 0 {
                evict();
            }
            if form >= 4 {
                fill(lines, 1);
            }
            let took = interrupt_free(|| {
                let begun = cycle32();
                match form {
                    0 | 4 => fill(lines, 7),
                    2 | 5 => copy(lines),
                    1 => {
                        claim(cache, lines);
                        fill(lines, 7);
                    }
                    _ => {
                        claim(cache, lines);
                        copy(lines);
                    }
                }
                cycle32().since(begun).count()
            });
            all += if place == 0 { 0 } else { took };
        }
        out[form] = all / 64;
    }
    out
}

/// The whole lines of a text of `length` octets at `address`, by their first address and their number: none under four.
fn whole_lines(address: usize, length: usize) -> Option<(usize, usize)> {
    let first = address.next_multiple_of(64);
    let end = (address + length) / 64 * 64;
    let lines = end.saturating_sub(first) / 64;
    (lines >= 4).then_some((first, lines))
}

/// Texts that begin at each octet of a line, of several lengths, copied by octets into cold places: the texts tried, those
/// whose lines were claimed, the lines claimed, the octets of a text that came wrong, and those beside it that changed.
fn edges(cache: &mut L1Cache) -> [u32; 16] {
    let mut out = [0_u32; 16];
    let octet = |place: usize, at: usize| {
        let word = &WALKED[place * PLACE + at / 64].0[at % 64 / 4];
        (word, (at % 4) * 8)
    };
    for length in [1472_usize, 1460, 1400, 512, 300, 256, 200, 64] {
        for offset in 0..64_usize {
            let place = offset;
            for line in &WALKED[place * PLACE..(place + 1) * PLACE] {
                for word in &line.0 {
                    word.store(0x5a5a_5a5a, Relaxed);
                }
            }
        }
        evict();
        for offset in 0..64_usize {
            let place = offset;
            let address = WALKED[place * PLACE].0.as_ptr().addr() + offset;
            interrupt_free(|| {
                if let Some((first, lines)) = whole_lines(address, length) {
                    if cache
                        .claim_unread(first as u32, lines as u32 * 64)
                        .0
                        .is_none()
                    {
                        panic!("a claim did not end");
                    }
                    out[1] += 1;
                    out[2] += lines as u32;
                }
                for at in 0..length {
                    let (word, shift) = octet(place, offset + at);
                    let value = (at as u32 * 7 + 1) & 0xff;
                    word.store(
                        word.load(Relaxed) & !(0xff << shift) | value << shift,
                        Relaxed,
                    );
                }
            });
            out[0] += 1;
        }
        evict();
        for offset in 0..64_usize {
            for at in 0..PLACE * 64 {
                let (word, shift) = octet(offset, at);
                let is = word.load(Relaxed) >> shift & 0xff;
                if (offset..offset + length).contains(&at) {
                    out[3] += u32::from(is != ((at - offset) as u32 * 7 + 1) & 0xff);
                } else {
                    out[4] += u32::from(is != 0x5a);
                    out[5] += 1;
                }
            }
        }
    }
    out
}

/// `asked`: 50 to 52 the edges; 0 to 2 what is shown; 10, 11, 12 many, with hart 1 at rest, loading, storing; 20 to 22 by the length; 30 to 32
/// by the form.
pub(crate) fn window(cache: &mut L1Cache, asked: u8) -> Window {
    let hart_1 = match asked {
        ..10 => 0,
        13..=15 => u32::from(asked - 13),
        _ => u32::from(asked % 10),
    };
    HART_1.store(hart_1, Relaxed);
    let begun = cycle32();
    // Hart 1 is at its walk.
    while cycle32().since(begun).count() < 3_200_000 {}
    let numbers = match asked {
        0..=2 => shows(cache, asked),
        10..=12 => many(cache, true),
        13..=15 => many(cache, false),
        3 => everywhere(cache),
        40..=42 => everywhere(cache),
        20..=22 => by_length(cache),
        50..=52 => edges(cache),
        _ => by_form(cache),
    };
    HART_1.store(0, Relaxed);
    Window { numbers }
}
