//! MEASURE: the product's restart behind a forced failure (tasks/734, P6).
use super::Entropy;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;

pub fn run<K: SettleCounter>(e: &mut Entropy<K>, rows: &mut [[u32; 8]; 4]) {
    let us = e.counter.cycles(SettleLimit::constant::<1>()).count();
    let [table, gates, long, _] = rows;
    let (mut before, mut refused, mut given, mut after, mut same) =
        (0_u32, 0_u32, 0_u32, 0_u32, 0_u32);
    let (mut least, mut most) = (u32::MAX, 0_u32);
    let (mut closed, mut open, mut unhealthy) = (0_u32, 0_u32, 0_u32);
    for round in 0..200_u32 {
        for _ in 0..10 {
            before = before.saturating_add(u32::from(e.random().is_err()));
        }
        e.registers.generator.words.modify_conf(|w| {
            if round % 2 == 0 {
                w.set_repetition_value_c(U32::constant::<1>());
            } else {
                w.set_adpative_value_c(U32::constant::<1>());
            }
        });
        let from = e.counter.sample();
        while e.counter.sample().since(from).count() < us.saturating_mul(100) {}
        refused = refused.saturating_add(u32::from(e.random().is_err()));
        let gate = |e: &Entropy<K>| e.registers.generator.clock.read_rng_ctrl().lp_rng_clk_en();
        closed = closed.saturating_add(u32::from(gate(e) == ClockGate::Disabled));
        let from = e.counter.sample();
        let word = e.random();
        let took = e.counter.sample().since(from).count();
        open = open.saturating_add(u32::from(gate(e) == ClockGate::Enabled));
        given = given.saturating_add(u32::from(word.is_ok()));
        least = least.min(took);
        most = most.max(took);
        unhealthy = unhealthy.saturating_add(u32::from(!e.status().is_healthy()));
        let mut last = word;
        for _ in 0..500 {
            let word = e.random();
            after = after.saturating_add(u32::from(word.is_err()));
            same = same.saturating_add(u32::from(word == last));
            last = word;
        }
    }
    *table = [1, before, refused, given, after, same, least, most];
    *gates = [2, us, closed, open, unhealthy, 0, 0, 0];
    let (mut errors, mut same) = (0_u32, 0_u32);
    let mut last = e.random();
    for _ in 0..100_000 {
        let word = e.random();
        errors = errors.saturating_add(u32::from(word.is_err()));
        same = same.saturating_add(u32::from(word == last));
        last = word;
    }
    *long = [3, 100_000, errors, same, 0, 0, 0, 0];
}
