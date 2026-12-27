//! MEASURE: what the generator does around a failed health test (tasks/734, P6).
use super::Entropy;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    trng::{TrngInit, debug_conf::HealthTestBypass},
};

/// A case, its variant, then six numbers.
pub type Row = [u32; 8];
pub const ROWS: usize = 48;

struct Bench<'e, K: SettleCounter> {
    e: &'e mut Entropy<K>,
    init: TrngInit,
    us: u32,
    rows: &'e mut [Row; ROWS],
    used: usize,
}

const NONE: u32 = u32::MAX;

impl<K: SettleCounter> Bench<'_, K> {
    fn row(&mut self, row: Row) {
        if let Some(place) = self.rows.get_mut(self.used) {
            *place = row;
            self.used = self.used.saturating_add(1);
        }
    }
    fn flag(&self) -> bool {
        self.e.registers.trng.read_int_raw().error_int_raw()
    }
    fn word(&self) -> u32 {
        self.e
            .registers
            .trng
            .read_crc_sync_data()
            .sw_crc_random_data_sync()
    }
    fn pause(&self, us: u32) {
        let from = self.e.counter.sample();
        while self.e.counter.sample().since(from).count() < us.saturating_mul(self.us) {}
    }
    /// The vendor's stop.
    fn stop(&mut self) {
        self.init.trigger_debug_conf_health_test_end();
        self.init.modify_conf(|w| {
            w.clear_random_output_mode()
                .clear_noise_crc_en()
                .clear_sample_enable();
        });
    }
    /// The vendor's start.
    fn start(&mut self, repetition: u32, adaptive: u32, limit: u16) {
        let clock = &mut self.e.registers.clock;
        clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_clk_en(ClockGate::Enabled);
        });
        self.init.modify_date(|w| {
            w.set_clk_en();
        });
        clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_rst_en(Reset::Asserted);
        });
        clock.modify_rng_ctrl(|w| {
            w.set_lp_rng_rst_en(Reset::Released);
        });
        self.cutoffs(repetition, adaptive);
        self.init.modify_debug_conf(|w| {
            w.set_startup_test_limit(limit)
                .set_health_test_bypass(HealthTestBypass::NotBypassed);
        });
        self.init.modify_conf(|w| {
            w.set_random_output_mode()
                .set_noise_crc_en()
                .set_sample_enable();
        });
        self.init.trigger_debug_conf_startup_test_start();
    }
    fn cutoffs(&mut self, repetition: u32, adaptive: u32) {
        let (Ok(repetition), Ok(adaptive)) = (U32::new(repetition), U32::new(adaptive)) else {
            return;
        };
        self.init.modify_conf(|w| {
            w.set_noise_source_sel(U32::constant::<0x10>())
                .set_noise_pos_sel(U32::constant::<0x10>())
                .set_repetition_value_c(repetition)
                .set_adpative_value_c(adaptive);
        });
    }
    fn good(&mut self) {
        self.stop();
        self.start(0x1f, 0x12, 1024);
        self.pause(5000);
    }
    fn clear(&mut self) {
        let seen = self.e.registers.trng.sample_int_raw();
        self.e.registers.trng.acknowledge_int_raw(seen);
    }
    /// Cycles until the flag stands, none in `us` microseconds.
    fn rises(&self, us: u32) -> u32 {
        let from = self.e.counter.sample();
        loop {
            let up = self.flag();
            let ran = self.e.counter.sample().since(from).count();
            if up {
                return ran;
            }
            if ran > us.saturating_mul(self.us) {
                return NONE;
            }
        }
    }
    fn code(&self) -> u32 {
        self.init.read_debug_conf().health_test_error_code().get()
    }
    /// `words` words two microseconds apart: how many repeat the one before, how many are zero
    /// and at which word the flag stood first.
    fn words(&self, words: u32) -> [u32; 3] {
        let (mut same, mut zero, mut flagged) = (0_u32, 0_u32, NONE);
        let mut last = self.word();
        for index in 0..words {
            self.pause(2);
            let word = self.word();
            same = same.saturating_add(u32::from(word == last));
            zero = zero.saturating_add(u32::from(word == 0));
            last = word;
            if flagged == NONE && self.flag() {
                flagged = index;
            }
        }
        [same, zero, flagged]
    }
    /// `count` trials; the row holds how many gave a number, the least, the mean and the most.
    fn series(
        &mut self,
        case: u32,
        variant: u32,
        count: u32,
        mut trial: impl FnMut(&mut Self) -> u32,
    ) {
        let (mut got, mut least, mut most, mut sum, mut missed) =
            (0_u32, NONE, 0_u32, 0_u64, 0_u32);
        for _ in 0..count {
            let ran = trial(self);
            if ran == NONE {
                missed = missed.saturating_add(1);
                if missed >= 3 {
                    break;
                }
                continue;
            }
            got = got.saturating_add(1);
            least = least.min(ran);
            most = most.max(ran);
            sum = sum.saturating_add(u64::from(ran));
        }
        let mean = u32::try_from(sum.checked_div(u64::from(got)).unwrap_or(0)).unwrap_or(NONE);
        let code = self.code();
        self.row([case, variant, got, least, mean, most, missed, code]);
    }
}

/// The seven cases of the plan. The generator ends as the boot starts it.
pub fn run<'e, K: SettleCounter>(e: &'e mut Entropy<K>, rows: &'e mut [Row; ROWS]) {
    let us = e.counter.cycles(SettleLimit::constant::<1>()).count();
    let Some(init) = e.registers.init.take() else {
        return;
    };
    let mut b = Bench {
        e,
        init,
        us,
        rows,
        used: 0,
    };
    // 0: as the boot left it: the flag, the block's clock bit, the code, cycles a microsecond.
    let date = u32::from(b.init.read_date().clk_en());
    let (flag, code) = (u32::from(b.flag()), b.code());
    let [same, zero, flagged] = b.words(1000);
    b.row([
        0,
        0,
        us,
        flag,
        date,
        code,
        same.saturating_add(zero),
        flagged,
    ]);
    // 10: the border between the startup test's error code and the later one's, in cycles.
    for (variant, limit) in (0_u32..).zip([64_u16, 1024, u16::MAX]) {
        for _ in 0..5 {
            let (mut low, mut high) = (0_u32, 50_000_u32.saturating_mul(b.us));
            let (mut first, mut last) = (NONE, NONE);
            while high.saturating_sub(low) > 32 {
                let middle = low.midpoint(high);
                b.stop();
                b.start(0x1f, 0x12, limit);
                let from = b.e.counter.sample();
                while b.e.counter.sample().since(from).count() < middle {}
                b.cutoffs(1, 0x12);
                let _ = b.rises(5000);
                if matches!(b.code(), 2 | 3) {
                    low = middle;
                    first = b.code();
                } else {
                    high = middle;
                    last = b.code();
                }
            }
            b.row([10, variant, limit.into(), low, high, first, last, 0]);
        }
    }
    b.good();
    // 1: the start to the flag, by the cutoffs and the limit.
    for (variant, (repetition, adaptive, limit)) in (0_u32..).zip([
        (1, 0x12, 1024),
        (1, 0x12, 64),
        (2, 0x12, 1024),
        (0x1f, 1, 1024),
        (0x1f, 1, 64),
        (0x1f, 2, 1024),
        (0x1f, 0x12, 1024),
    ]) {
        b.series(1, variant, 100, |b| {
            b.stop();
            b.start(repetition, adaptive, limit);
            b.rises(5000)
        });
    }
    // 2 and 3 by either cutoff.
    for (variant, (repetition, adaptive)) in (0_u32..).zip([(1, 0x12), (0x1f, 1)]) {
        b.good();
        b.cutoffs(repetition, adaptive);
        let rose = b.rises(5000);
        let (flag, code) = (u32::from(b.flag()), b.code());
        let [same, zero, _] = b.words(1000);
        b.row([2, variant, 1000, same, zero, rose, flag, code]);
        b.series(3, variant, 100, |b| {
            b.clear();
            b.rises(5000)
        });
        // 4: the cutoffs good again, and a clear alone.
        b.cutoffs(0x1f, 0x12);
        b.clear();
        let [same, zero, flagged] = b.words(100_000);
        let code = b.code();
        b.row([
            4,
            variant,
            100_000,
            same,
            zero,
            flagged,
            u32::from(b.flag()),
            code,
        ]);
        // 5: the stop and the set-up, from a failure.
        b.cutoffs(repetition, adaptive);
        let rose = b.rises(5000);
        b.stop();
        b.start(0x1f, 0x12, 1024);
        let [same, zero, flagged] = b.words(100_000);
        b.row([
            5,
            variant,
            100_000,
            same,
            zero,
            flagged,
            u32::from(b.flag()),
            rose,
        ]);
    }
    // 6: the set-up to the first word that differs from the one the reset left, by the limit.
    for (variant, limit) in (0_u32..).zip([1024_u16, 64, u16::MAX]) {
        let mut least = NONE;
        let mut held = 0;
        b.series(6, variant, 100, |b| {
            b.stop();
            b.start(0x1f, 0x12, limit);
            let from = b.e.counter.sample();
            let first = b.word();
            held = first;
            loop {
                let word = b.word();
                let ran = b.e.counter.sample().since(from).count();
                if word != first {
                    least = least.min(word);
                    return ran;
                }
                if ran > 5000_u32.saturating_mul(b.us) {
                    return NONE;
                }
            }
        });
        b.row([60, variant, held, least, 0, 0, 0, 0]);
    }
    // 61: the first ten words behind a set-up, a microsecond apart.
    b.stop();
    b.start(0x1f, 0x12, 1024);
    let mut first = [0; 6];
    for word in &mut first {
        *word = b.word();
        b.pause(1);
    }
    let [one, two, three, four, five, six] = first;
    b.row([61, 0, one, two, three, four, five, six]);
    // 62: when the control word changes behind a good start.
    b.stop();
    b.start(0x1f, 0x12, 1024);
    let from = b.e.counter.sample();
    let read = |b: &Bench<'_, K>| (b.init.read_debug_conf().debug_data(), b.code());
    let mut last = read(&b);
    let (mut changes, mut at, mut latest) = (0_u32, NONE, 0_u32);
    loop {
        let now = read(&b);
        let ran = b.e.counter.sample().since(from).count();
        if now != last {
            changes = changes.saturating_add(1);
            at = at.min(ran);
            latest = ran;
            last = now;
        }
        if ran > 20_000_u32.saturating_mul(b.us) {
            break;
        }
    }
    b.row([62, 0, changes, at, latest, last.0.into(), last.1, 0]);
    // 7: the block's own clock bit, lost to the reset, then set behind it.
    b.good();
    let bit = u32::from(b.init.read_date().clk_en());
    let [same, zero, flagged] = b.words(1000);
    b.row([7, 0, bit, 1000, same, zero, flagged, 0]);
    b.init.modify_date(|w| {
        w.set_clk_en();
    });
    let bit = u32::from(b.init.read_date().clk_en());
    let [same, zero, flagged] = b.words(1000);
    b.row([7, 1, bit, 1000, same, zero, flagged, 0]);
    b.good();
    let (flag, used) = (u32::from(b.flag()), b.used);
    b.row([99, 0, flag, u32::try_from(used).unwrap_or(0), 0, 0, 0, 0]);
    let Bench { e, init, .. } = b;
    e.registers.init = Some(init);
}
