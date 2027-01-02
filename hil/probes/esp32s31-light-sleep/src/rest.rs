//! The PSRAM out of its clocks and back, with no sleep between: the program's code and data lie in it, and a
//! pattern beside them, written anew before each turn and read behind it.

use oer_hil_services_light_sleep::{PATTERN_WORDS, Rest, Rested, Turns};
use oer_portable_machine_mmio::write_volatile;
use oer_portable_memory_placement::retained::RetainedGuard;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{DomainDuration, Duration};
use oer_soc_espressif_esp32s31_composition::{console::ConsoleClock, start::Timer};
use oer_soc_espressif_esp32s31_drivers_cache::L1Cache;
use oer_soc_espressif_esp32s31_hal::system::{
    boot::{BootClockTree, RunningClocks},
    radio_parts::RadioParts,
};
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, Shares, holder, node};

use crate::{
    psram::{Cycles, Psram},
    voltage::Voltage,
};

oer_soc_espressif_family_contracts_layout::retained_static! {
    static RECORD: Words;
}

/// What tells a record from what another image, or none, left here.
const MARK: u32 = 0x7073_7265;

/// The record as the memory has it: every bit pattern is a value.
#[derive(Clone, Copy, bytemuck::AnyBitPattern)]
#[repr(C)]
struct Words {
    mark: u32,
    asked: u32,
    for_ms: u32,
    begun: u32,
    ended: u32,
    refused: u32,
    wrong: u32,
    shortest_us: u32,
    longest_us: u32,
}

/// The record held by one request.
struct Kept(RetainedGuard<'static, Words>);

impl Kept {
    /// A new record; none while another has it, which none does.
    fn new(asked: Rest) -> Option<Self> {
        let mut words = RECORD.try_lock()?;
        let new = Words {
            mark: MARK,
            asked: asked.times.into(),
            for_ms: asked.for_ms,
            begun: 0,
            ended: 0,
            refused: 0,
            wrong: 0,
            shortest_us: u32::MAX,
            longest_us: 0,
        };
        write_volatile(&mut *words, new);
        Some(Self(words))
    }

    fn change(&mut self, change: impl FnOnce(&mut Words)) {
        let mut words = *self.0;
        change(&mut words);
        write_volatile(&mut *self.0, words);
    }
}

/// The record of the last request, of this start or one before.
pub fn last() -> Rested {
    let words = RECORD
        .try_lock()
        .map(|words| *words)
        .filter(|words| words.mark == MARK);
    let count = |word: u32| u16::try_from(word).unwrap_or(u16::MAX);
    Rested {
        last: words.map(|words| Turns {
            asked: count(words.asked),
            for_ms: words.for_ms,
            begun: count(words.begun),
            ended: count(words.ended),
            refused: count(words.refused),
            wrong: words.wrong,
            shortest_us: words.shortest_us,
            longest_us: words.longest_us,
        }),
    }
}

/// The pattern's words.
pub type Pattern = [u32; PATTERN_WORDS];

/// The pattern of one turn: each word by its place and the turn.
fn words_of(turn: u32) -> impl Iterator<Item = u32> {
    (0_u32..).map(move |at| at.wrapping_mul(0x9e37_79b1) ^ turn.wrapping_mul(0x0101_0101))
}

/// What a turn takes, each but the console's share, which comes with the console's rest.
pub struct Owners {
    pub clocks: RunningClocks,
    pub flash: Share<node::BasebandPll, holder::Flash>,
    pub radio: Share<node::Reference160, holder::Radio>,
    pub crypto: Share<node::Reference240, holder::Crypto>,
    /// The radio's parts, at rest: no radio runs in this image.
    pub parts: RadioParts,
    pub voltage: Voltage,
    pub psram: Psram,
    pub cache: L1Cache,
}

impl Owners {
    /// The turns of `asked`, with `console`, whose device is off USB, and the voltage's loop stopped meanwhile. The
    /// 480 MHz PLL runs on, so the flash does too, which nobody reads meanwhile.
    pub async fn turns(
        self,
        console: ConsoleClock,
        pattern: &mut Pattern,
        asked: Rest,
        timer: &Timer<'_>,
    ) -> (Self, ConsoleClock) {
        let mut owners = self;
        owners.voltage.stop();
        let shares = Shares {
            flash: owners.flash,
            console,
            radio: owners.radio,
            voltage: owners.voltage.share,
            crypto: owners.crypto,
        };
        let mut tree = owners.clocks.rejoin(shares, &mut owners.parts).tree;
        let last = tree.clocks.open_reference_160m();
        if let Some(mut kept) = Kept::new(asked) {
            for turn in 0..asked.times {
                one(
                    &mut Lent {
                        psram: &mut owners.psram,
                        parts: &mut owners.parts,
                        cache: &mut owners.cache,
                        tree: &mut tree,
                    },
                    pattern,
                    (turn.into(), Duration::from_millis(asked.for_ms)),
                    &mut kept,
                    timer,
                );
                // The executor feeds the watchdog.
                if let Some(until) = timer.now().checked_add(BETWEEN) {
                    timer.wait_until(until).await;
                }
            }
        }
        let (tree, shares) = tree.share_out(last);
        owners.clocks = tree.running();
        owners.flash = shares.flash;
        owners.radio = shares.radio;
        owners.crypto = shares.crypto;
        owners.voltage.share = shares.voltage;
        owners.voltage.start(timer);
        (owners, shares.console)
    }
}

const BETWEEN: Duration = Duration::from_millis(1);

/// What one turn is lent.
struct Lent<'a> {
    psram: &'a mut Psram,
    parts: &'a mut RadioParts,
    cache: &'a mut L1Cache,
    tree: &'a mut BootClockTree,
}

/// One turn: the pattern written, the clocks off for as long as it is told, the pattern read.
fn one(
    lent: &mut Lent<'_>,
    pattern: &mut Pattern,
    (turn, time): (u32, Duration),
    kept: &mut Kept,
    timer: &Timer<'_>,
) {
    for (word, value) in pattern.iter_mut().zip(words_of(turn)) {
        *word = value;
    }
    // The compiler may not say by itself what the words hold behind the turn.
    let pattern = core::hint::black_box(pattern);
    kept.change(|words| words.begun = words.begun.saturating_add(1));
    let began = timer.now();
    let rested = lent
        .psram
        .unclocked(lent.tree, lent.parts, lent.cache, |clock| held(clock, time));
    let took = timer.now().saturating_duration_since(began).as_micros();
    let took = u32::try_from(took).unwrap_or(u32::MAX);
    let wrong = pattern
        .iter()
        .zip(words_of(turn))
        .filter(|(word, value)| **word != *value)
        .count();
    kept.change(|words| {
        words.ended = words.ended.saturating_add(1);
        if rested.is_err() {
            words.refused = words.refused.saturating_add(1);
        }
        words.wrong = words
            .wrong
            .saturating_add(u32::try_from(wrong).unwrap_or(u32::MAX));
        words.shortest_us = words.shortest_us.min(took);
        words.longest_us = words.longest_us.max(took);
    });
}

/// Nothing for `time`, by the hart's cycles.
#[inline(always)]
fn held(clock: &Cycles, time: Duration) {
    let end = clock
        .now()
        .saturating_add(DomainDuration::from_micros(time.as_micros()));
    while clock.now() < end {}
}
