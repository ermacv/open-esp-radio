//! What it costs to copy a datagram's text and to sum it as it is copied, by the form of the loop, by where the text and
//! the loop lie, and by what of them the caches hold.
//!
//! Each loop is here twice, with ordinary code in the PSRAM and in the SRAM ([`uncached`]), so nothing that one calls is the
//! other's: what a loop of the SRAM reaches lies there too.

use core::hint::black_box;
use core::mem::MaybeUninit;

use bytemuck::Pod;
use oer_hil_services_hart_1::{Code, Form, GOES, Side, TEXT, Text, TextLies, TextLines, Texts};
use oer_ip_espressif_cache_block::{Discarded, DropInstructions, Line, Lines, Work, WriteBack};
use oer_portable_machine_riscv::{HartCycles, cycle32, instret64};
use oer_portable_memory_hot::uncached;
use oer_portable_memory_placement::{Next, Place, Rights, zeroed::zeroed};
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::Index;
use oer_portable_values_counter::Ticks;
use oer_portable_values_wire::{aligned_words, aligned_words_mut, octets_of_word};
use oer_protocols_network_wire::checksum::Checksum;
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_family_platform_runtime::placed_static;

/// The lines of one text, whose first octet lies up to a word past a line's.
const LINES: usize = TEXT as usize / size_of::<Line>() + 1;
const _: () = {
    if LINES * size_of::<Line>() < TEXT as usize + 3 {
        panic!("a text lies in its lines wherever it begins");
    }
};
type Held = [Line; LINES];
/// Looks at the cache's engine until its work ended: far above what so few lines take.
const LOOKS: u32 = 1_000_000;
/// The octets of a loop's code that are thrown out of the instruction cache: more than the longest has.
const LOOP: Offset = Offset::new(2_048);

type Last = crate::image::BeforeTexts;
type OfNearTo = Next<Next<Next<Next<Last>>>>;

static FAR_FROM: Place<Next<Last>, Held> = Place::new(zeroed());
static FAR_TO: Place<Next<Next<Last>>, Held> = Place::new(zeroed());
static ALL: Place<Next<OfNearTo>, MaybeUninit<Memories>> = Place::new(MaybeUninit::uninit());
placed_static! {
    static NEAR_FROM: Place<Next<Next<Next<Last>>>, Held> = Place::new(zeroed()), in critical_data "hart_texts";
    static NEAR_TO: Place<OfNearTo, Held> = Place::new(zeroed()), in critical_data "hart_texts";
}

/// The memory of the texts, of which each run takes two.
pub struct Memories {
    near: Ends,
    far: Ends,
}

/// Where a text comes from and goes to.
struct Ends {
    from: &'static mut [Line],
    to: &'static mut [Line],
}

impl Memories {
    pub fn take(rights: Rights<Next<Last>>) -> &'static mut Self {
        let (far_from, rights) = rights.next();
        let (far_to, rights) = rights.next();
        let (near_from, rights) = rights.next();
        let (near_to, rights) = rights.next();
        let (all, _rights) = rights.next();
        ALL.take(all).write(Self {
            near: Ends {
                from: NEAR_FROM.take(near_from),
                to: NEAR_TO.take(near_to),
            },
            far: Ends {
                from: FAR_FROM.take(far_from),
                to: FAR_TO.take(far_to),
            },
        })
    }
}

/// Have the cache's engine do `work`: it comes back once that ended; none where the engine does not end.
fn done<W: Work>(cache: &mut L1Cache, work: W) -> Option<W> {
    let idle = cache.sync_engine().idle().ok()?;
    let mut running = idle.over(work).start().ok()?;
    for _ in 0..LOOKS {
        running = match running.ended() {
            Ok(work) => return Some(work),
            Err(running) => running,
        };
    }
    None
}

/// Write the lines of `memory` back, and have the cache hold none of them.
fn throw_out(cache: &mut L1Cache, memory: &mut &'static mut [Line]) -> Option<()> {
    let octets = Offset::of_usize(size_of_val(&**memory))?;
    let start = Address::of_usize(memory.as_ptr().addr())?;
    done(cache, WriteBack(Lines::cover(start, octets).ok()?))?;
    let given = match Discarded::new(core::mem::take(memory)) {
        Ok(given) => given,
        Err(refused) => {
            *memory = refused.memory;
            return None;
        }
    };
    *memory = done(cache, given)?.into_memory();
    Some(())
}

/// `all` by `STEP`, and what is left: as the slices' own `as_chunks`, which this tree's rules do not let an image call,
/// for a step of none panics.
#[inline(always)]
fn steps_of<T: Pod, const STEP: usize>(all: &[T]) -> (&[[T; STEP]], &[T]) {
    let (_, steps, rest) = bytemuck::pod_align_to(all);
    (steps, rest)
}

#[inline(always)]
fn steps_mut<T: Pod, const STEP: usize>(all: &mut [T]) -> (&mut [[T; STEP]], &mut [T]) {
    let (_, steps, rest) = bytemuck::pod_align_to_mut(all);
    (steps, rest)
}

const fn add(sum: u32, word: u32) -> u32 {
    let (added, carried) = sum.overflowing_add(word);
    added.wrapping_add(carried as u32)
}

/// The octets at an edge: none or two, as each side lies here.
#[inline(always)]
fn edge(from: &[u8], to: &mut [u8]) -> u32 {
    match (from.first_chunk::<2>(), to.first_chunk_mut::<2>()) {
        (Some(from), Some(to)) => {
            *to = *from;
            u32::from(u16::from_le_bytes(*from))
        }
        _ => 0,
    }
}

/// A text by its edges and its whole words: with `$alike` where both sides lie alike in their words, else [`apart`]. The
/// sum is one of the machine's order, which folds to that of the text. A macro, so that what each loop calls is in it and
/// lies where it does.
macro_rules! over {
    ($from:ident, $to:ident, $alike:ident) => {{
        let (head, words, tail) = aligned_words($from);
        let Some((head_to, rest)) = $to.split_at_mut_checked(head.len()) else {
            return 0;
        };
        let Some((words_to, tail_to)) = rest.split_at_mut_checked(size_of_val(words)) else {
            return 0;
        };
        let edges = add(edge(head, head_to), edge(tail, tail_to));
        let of_the_words = match aligned_words_mut(words_to) {
            ([], whole, []) => $alike(words, whole),
            _ => apart(words, words_to),
        };
        add(edges, of_the_words)
    }};
}

/// Four words a step, a length asked for on each side, and four sums.
#[inline(always)]
fn fours_alike(words: &[u32], mut out: &mut [u32]) -> u32 {
    let (mut first, mut second, mut third, mut fourth) = (0, 0, 0, 0);
    let mut rest = words;
    while let Some(([a, b, c, d], next)) = rest.split_first_chunk::<4>() {
        let Some((into, after)) = core::mem::take(&mut out).split_first_chunk_mut::<4>() else {
            break;
        };
        *into = [*a, *b, *c, *d];
        first = add(first, *a);
        second = add(second, *b);
        third = add(third, *c);
        fourth = add(fourth, *d);
        rest = next;
        out = after;
    }
    let mut sum = add(add(first, second), add(third, fourth));
    for (word, into) in rest.iter().zip(out) {
        *into = *word;
        sum = add(sum, *word);
    }
    sum
}

/// The same where they do not, by octets, of every form: what goes there is no form's own.
#[inline(always)]
fn apart(words: &[u32], out: &mut [u8]) -> u32 {
    let (into, _) = steps_mut::<_, 4>(out);
    let mut sum = 0;
    for (word, into) in words.iter().zip(into) {
        *into = octets_of_word(*word);
        sum = add(sum, *word);
    }
    sum
}

/// So many words a step, by one length for both sides, and one sum.
macro_rules! in_steps_of {
    ($name:ident, $step:literal: $($word:ident)+) => {
        #[inline(always)]
        fn $name(words: &[u32], out: &mut [u32]) -> u32 {
            let (steps, rest) = steps_of::<_, $step>(words);
            let (into, rest_into) = steps_mut::<_, $step>(out);
            let mut sum = 0;
            for (step, into) in steps.iter().zip(into) {
                let [$($word),+] = *step;
                *into = [$($word),+];
                $(sum = add(sum, $word);)+
            }
            for (word, into) in rest.iter().zip(rest_into) {
                *into = *word;
                sum = add(sum, *word);
            }
            sum
        }
    };
}

in_steps_of!(ones_alike, 4: a b c d);
in_steps_of!(eights_alike, 8: a b c d e f g h);
in_steps_of!(sixteens_alike, 16: a b c d e f g h i j k l m n o p);

/// Eight words a step and one sum of 64 bits.
#[inline(always)]
fn wide_alike(words: &[u32], out: &mut [u32]) -> u32 {
    let (steps, rest) = steps_of::<_, 8>(words);
    let (into, rest_into) = steps_mut::<_, 8>(out);
    let mut sum = 0_u64;
    for (step, into) in steps.iter().zip(into) {
        let [a, b, c, d, e, f, g, h] = *step;
        *into = [a, b, c, d, e, f, g, h];
        sum = sum.wrapping_add(u64::from(a));
        sum = sum.wrapping_add(u64::from(b));
        sum = sum.wrapping_add(u64::from(c));
        sum = sum.wrapping_add(u64::from(d));
        sum = sum.wrapping_add(u64::from(e));
        sum = sum.wrapping_add(u64::from(f));
        sum = sum.wrapping_add(u64::from(g));
        sum = sum.wrapping_add(u64::from(h));
    }
    for (word, into) in rest.iter().zip(rest_into) {
        *into = *word;
        sum = sum.wrapping_add(u64::from(*word));
    }
    let [a, b, c, d, e, f, g, h] = sum.to_le_bytes();
    add(
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    )
}

/// Eight words a step copied, and no sum.
#[inline(always)]
fn copies_alike(words: &[u32], out: &mut [u32]) -> u32 {
    let (steps, rest) = steps_of::<_, 8>(words);
    let (into, rest_into) = steps_mut::<_, 8>(out);
    for (step, into) in steps.iter().zip(into) {
        let [a, b, c, d, e, f, g, h] = *step;
        *into = [a, b, c, d, e, f, g, h];
        // The step stays a step: the compiler would else call its `memcpy` for the whole.
        black_box(());
    }
    for (word, into) in rest.iter().zip(rest_into) {
        *into = *word;
        black_box(());
    }
    0
}

/// Eight words a step summed, and no copy.
#[inline(always)]
fn sums(from: &[u8]) -> u32 {
    let (head, words, tail) = aligned_words(from);
    let halves = |octets: &[u8]| {
        octets
            .first_chunk::<2>()
            .map_or(0, |octets| u32::from(u16::from_le_bytes(*octets)))
    };
    let (steps, rest) = steps_of::<_, 8>(words);
    let mut sum = add(halves(head), halves(tail));
    for [a, b, c, d, e, f, g, h] in steps {
        sum = add(sum, *a);
        sum = add(sum, *b);
        sum = add(sum, *c);
        sum = add(sum, *d);
        sum = add(sum, *e);
        sum = add(sum, *f);
        sum = add(sum, *g);
        sum = add(sum, *h);
    }
    for word in rest {
        sum = add(sum, *word);
    }
    sum
}

/// The compiler makes three calls of its `memcpy` of this, which every image has in the SRAM: an image's checks take a
/// copy above 512 octets for a state that is moved.
#[inline(always)]
fn by_the_compiler(from: &[u8], to: &mut [u8]) {
    const LEFT: usize = TEXT as usize - 2 * 512;
    let Some((from_first, from)) = from.split_first_chunk::<512>() else {
        return;
    };
    let Some((to_first, to)) = to.split_first_chunk_mut::<512>() else {
        return;
    };
    *to_first = *from_first;
    let Some((from_second, from)) = from.split_first_chunk::<512>() else {
        return;
    };
    let Some((to_second, to)) = to.split_first_chunk_mut::<512>() else {
        return;
    };
    *to_second = *from_second;
    if let (Some(from), Some(to)) = (from.first_chunk::<LEFT>(), to.first_chunk_mut::<LEFT>()) {
        *to = *from;
    }
}

/// lwIP's second form behind the copy, a half at a time: what ESP-IDF takes by default.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/lwip/port/include/lwipopts.h` (`LWIP_CHKSUM_ALGORITHM`), and lwIP's
/// `src/core/inet_chksum.c` (`lwip_standard_chksum`, version 2): the form of its loop alone.
#[inline(always)]
fn halves_behind(from: &[u8], to: &mut [u8]) -> u32 {
    by_the_compiler(from, to);
    let (halves, _) = steps_of::<_, 2>(to);
    let mut sum = 0_u32;
    for half in halves {
        sum = sum.wrapping_add(u32::from(u16::from_le_bytes(*half)));
    }
    sum
}

macro_rules! twice {
    ($($form:ident: $far:ident, $near:ident = |$from:ident, $to:ident| $body:expr;)+) => {
        $(
            #[inline(never)]
            fn $far($from: &[u8], $to: &mut [u8]) -> u32 { $body }
            #[uncached]
            fn $near($from: &[u8], $to: &mut [u8]) -> u32 { $body }
        )+

        /// Go once by `form`, whose loop lies in the PSRAM.
        #[inline(always)]
        fn go_far(form: Form, from: &[u8], to: &mut [u8]) -> u32 {
            match form {
                Form::Nothing => 0,
                Form::Product => product(from, to),
                Form::Memcpy => memcpy(from, to),
                Form::HalvesBehind => halves(from, to),
                $(Form::$form => $far(from, to),)+
            }
        }

        /// The same in the SRAM; none for a form that calls what the whole image calls.
        #[inline(always)]
        fn go_near(form: Form, from: &[u8], to: &mut [u8]) -> Option<u32> {
            Some(match form {
                Form::Nothing => 0,
                Form::Product | Form::Memcpy | Form::HalvesBehind => return None,
                $(Form::$form => $near(from, to),)+
            })
        }

        /// Where the code of `form` begins that lies in the PSRAM.
        fn begins(form: Form) -> usize {
            let form: *const () = match form {
                Form::Nothing => core::ptr::null(),
                Form::Product => product as *const (),
                Form::Memcpy => memcpy as *const (),
                Form::HalvesBehind => halves as *const (),
                $(Form::$form => $far as *const (),)+
            };
            form.addr()
        }
    };
}

twice! {
    Fours: fours_far, fours_near = |from, to| over!(from, to, fours_alike);
    FoursOneSum: ones_far, ones_near = |from, to| over!(from, to, ones_alike);
    Eights: eights_far, eights_near = |from, to| over!(from, to, eights_alike);
    Sixteens: sixteens_far, sixteens_near = |from, to| over!(from, to, sixteens_alike);
    EightsWide: wide_far, wide_near = |from, to| over!(from, to, wide_alike);
    Copies: copies_far, copies_near = |from, to| over!(from, to, copies_alike);
    Sums: sums_far, sums_near = |from, _to| sums(from);
}

/// The product's own, as it is called there.
#[inline(never)]
fn product(from: &[u8], to: &mut [u8]) -> u32 {
    let sum = Checksum::new().copied(from, to).map_or(0, Checksum::finish);
    u32::from((!sum).to_be())
}

#[inline(never)]
fn memcpy(from: &[u8], to: &mut [u8]) -> u32 {
    by_the_compiler(from, to);
    0
}

#[inline(never)]
fn halves(from: &[u8], to: &mut [u8]) -> u32 {
    halves_behind(from, to)
}

/// A sum of the machine's order, folded.
fn folded(sum: u32) -> u32 {
    let once = (sum & 0xFFFF).wrapping_add(sum >> 16);
    (once & 0xFFFF).wrapping_add(once >> 16)
}

const fn does(form: Form) -> (Copied, Summed) {
    match form {
        Form::Nothing => (Copied::No, Summed::No),
        Form::Memcpy | Form::Copies => (Copied::Yes, Summed::No),
        Form::Sums => (Copied::No, Summed::Yes),
        Form::Product
        | Form::HalvesBehind
        | Form::Fours
        | Form::FoursOneSum
        | Form::Eights
        | Form::Sixteens
        | Form::EightsWide => (Copied::Yes, Summed::Yes),
    }
}

/// Whether a form copies, and whether it sums.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Copied {
    No,
    Yes,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Summed {
    No,
    Yes,
}

/// Go [`GOES`] times as `asked`; none where a form is asked for that is not there, a place past a word, or the cache's
/// engine does not end.
#[inline(never)]
pub fn goes(cache: &mut L1Cache, memories: &mut Memories, asked: Text) -> Option<Texts> {
    let Memories { near, far } = memories;
    let (near_from, far_from) = (&mut near.from, &mut far.from);
    let (near_to, far_to) = (&mut near.to, &mut far.to);
    let from = match asked.from.lies {
        TextLies::Sram => near_from,
        TextLies::Psram => far_from,
    };
    let to = match asked.to.lies {
        TextLies::Sram => near_to,
        TextLies::Psram => far_to,
    };
    let within = |side: Side| {
        let at = usize::from(side.off);
        (at < 4).then_some(at..at.wrapping_add(TEXT as usize))
    };
    let (from_at, to_at) = (within(asked.from)?, within(asked.to)?);
    for (at, octet) in bytemuck::cast_slice_mut::<_, u8>(from)
        .iter_mut()
        .enumerate()
    {
        *octet = octet_at(at);
    }
    let expected = folded(sums(
        bytemuck::cast_slice::<_, u8>(from).get(from_at.clone())?,
    ));
    let mut took = [Took::default(); GOES as usize];
    let mut wrong = 0_u32;
    // The first go of all lies outside the count: it meets the loop cold.
    for go in core::iter::once(None).chain(Index::<{ GOES as usize }>::every().map(Some)) {
        if asked.lines == TextLines::ThrownOut {
            throw_out(cache, from)?;
            throw_out(cache, to)?;
        }
        if asked.code == Code::PsramCold {
            let start = Address::of_usize(begins(asked.form))?;
            done(cache, DropInstructions(Lines::cover(start, LOOP).ok()?))?;
        }
        let text = bytemuck::cast_slice::<_, u8>(from).get(from_at.clone())?;
        let place = bytemuck::cast_slice_mut::<_, u8>(to).get_mut(to_at.clone())?;
        let (text, place) = (black_box(text), black_box(place));
        let instructions = instret64();
        let began = cycle32();
        let sum = match asked.code {
            Code::Psram | Code::PsramCold => go_far(asked.form, text, place),
            Code::Sram => go_near(asked.form, text, place)?,
        };
        let cycles = cycle32().since(began);
        let instructions = instret64().wrapping_sub(instructions);
        let sum = black_box(sum);
        let (copied, summed) = does(asked.form);
        let text = bytemuck::cast_slice::<_, u8>(from).get(from_at.clone())?;
        let place = bytemuck::cast_slice_mut::<_, u8>(to).get_mut(to_at.clone())?;
        if (summed == Summed::Yes && folded(sum) != expected)
            || (copied == Copied::Yes && *text != *place)
        {
            wrong = wrong.saturating_add(1);
        }
        place.fill(0);
        if let Some(go) = go {
            *go.slot(&mut took) = Took {
                cycles,
                instructions: u32::try_from(instructions).unwrap_or(u32::MAX),
            };
        }
    }
    let cycles = || took.iter().map(|took| took.cycles.count());
    let least = took.iter().min_by_key(|took| took.cycles.count())?;
    // A sort calls itself, which no image's stack bears unproven.
    let median = cycles().find(|of| {
        let before = cycles().filter(|other| other < of).count();
        let up_to = cycles().filter(|other| other <= of).count();
        (before..up_to).contains(&(GOES as usize / 2))
    })?;
    Some(Texts {
        least_cycles: least.cycles.count(),
        median_cycles: median,
        longest_cycles: cycles().max()?,
        instructions: least.instructions,
        wrong,
    })
}

#[derive(Clone, Copy, Default)]
struct Took {
    cycles: Ticks<HartCycles>,
    instructions: u32,
}

/// What lies at `at` of a text: no word is like the one before it.
fn octet_at(at: usize) -> u8 {
    let [low, ..] = at.wrapping_mul(0x9d).wrapping_add(0x3b).to_le_bytes();
    low
}
