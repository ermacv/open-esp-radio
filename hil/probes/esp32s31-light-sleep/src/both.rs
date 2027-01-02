//! Both harts at work, and the chip asleep between: what hart 1 does is `second.rs`'s.

use core::{
    future::poll_fn,
    sync::atomic::{AtomicU32, Ordering::SeqCst},
    task::Poll,
};

use embassy_futures::yield_now;
use oer_hil_services_light_sleep::{Both, BothDid, How, Sleep, What};
use oer_portable_time_contracts_clock::Clock as _;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_hal::power::sleep::Depth;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Reference160Open;
use oer_soc_espressif_esp32s31_sleep::{self as light_sleep, Asked, Piece};

use crate::{
    record,
    rest::{By, LATE, Lent, One, one, waited},
    second::{self, Order, Told},
};

/// How often hart 1 was held, and how often while it worked: seen by who holds it.
static HELD: AtomicU32 = AtomicU32::new(0);
static OVERLAPS: AtomicU32 = AtomicU32::new(0);
/// The last question of `Order::Ping`, and how often hart 1 was held before it had served it.
static ASKED: AtomicU32 = AtomicU32::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);
/// How often this hart was about to sleep over an answer that had woken its task.
static OVERSLEPT: AtomicU32 = AtomicU32::new(0);

/// Hart 1 is held: what it must not have left behind.
pub fn held() {
    HELD.store(HELD.load(SeqCst).wrapping_add(1), SeqCst);
    if second::works() {
        OVERLAPS.store(OVERLAPS.load(SeqCst).wrapping_add(1), SeqCst);
    }
    if second::served() != ASKED.load(SeqCst) {
        LOST.store(LOST.load(SeqCst).wrapping_add(1), SeqCst);
    }
}

/// No task of this hart was woken, and hart 1 is held: whether an answer lies there nevertheless, which a task waits for.
pub fn unwoken(told: &second::Receives<Told>) {
    if !told.is_empty() {
        OVERSLEPT.store(OVERSLEPT.load(SeqCst).wrapping_add(1), SeqCst);
    }
}

const fn more(count: &mut u32) {
    *count = count.saturating_add(1);
}

fn micros(time: Duration) -> u32 {
    u32::try_from(time.as_micros()).unwrap_or(u32::MAX)
}

/// The run that the record is made of.
struct Run<'r, 'l, 't> {
    lent: &'r mut Lent<'l>,
    by: &'r mut By,
    timer: &'r Timer<'t>,
    did: BothDid,
    /// What a start behind the watchdog tells of it.
    kept: record::Kept,
    reference: Option<Reference160Open>,
    /// What did not come back: nothing else goes on then.
    lost: Option<light_sleep::Lost>,
}

impl Run<'_, '_, '_> {
    async fn order(&mut self, order: Order) {
        self.by.orders.ready().await.send(order);
    }

    async fn told(&mut self) -> Option<Told> {
        self.by.told.ready().await;
        self.by.told.try_receive()
    }

    /// One ask for a sleep. Whether it slept.
    fn sleep(&mut self, length: Duration) -> bool {
        let asked = Asked {
            depth: Depth::Deep,
            length: Piece::of(length),
            late: LATE,
        };
        let began = self.timer.now();
        self.kept.begins();
        self.kept.of_both(micros(length));
        match one(self.lent, self.by, asked, self.timer) {
            One::Slept(light_sleep::Ended::Up {
                reference,
                outcome,
                rate,
                given,
                ..
            }) => {
                let (how, steps) = crate::rest::told(outcome);
                self.kept.ended(how, steps, 0);
                if let Some(rate) = rate {
                    self.kept.measured(rate.get());
                }
                self.kept.back(0, micros(given));
                self.reference = Some(reference);
                more(&mut self.did.slept);
                let slept = self.timer.now().saturating_duration_since(began);
                self.did.slept_us = self.did.slept_us.saturating_add(slept.as_micros());
                self.did.answer_us = self.did.answer_us.max(micros(self.by.answer));
                true
            }
            One::Slept(light_sleep::Ended::Down { lost, .. }) => {
                self.lost = Some(lost);
                true
            }
            One::Busy => {
                more(&mut self.did.busy);
                false
            }
            One::Woken => {
                more(&mut self.did.woken);
                false
            }
        }
    }

    /// As [`Self::sleep`], asked again until hart 1 rests.
    async fn sleeps(&mut self, length: Duration) {
        while !self.sleep(length) {
            waited(self.timer, Duration::from_micros(200)).await;
        }
    }

    async fn turn(&mut self, both: Both, turn: u32) {
        let length = Duration::from_millis(both.for_ms);
        match both.what {
            What::Pattern => {
                self.order(Order::Write(turn)).await;
                self.told().await;
                self.sleeps(length).await;
                self.order(Order::Read(turn)).await;
                if let Some(Told::Wrong(wrong)) = self.told().await {
                    self.did.wrong = self.did.wrong.saturating_add(wrong);
                }
            }
            What::DueWithin | What::DueFar => {
                let ahead = match both.what {
                    What::DueFar => Duration::from_secs(60),
                    _ => Duration::from_millis(both.for_ms / 2),
                };
                let Some(at) = self.timer.now().checked_add(ahead) else {
                    return;
                };
                self.order(Order::At(at)).await;
                self.sleeps(length).await;
                let awake = self.timer.now();
                waited(self.timer, Duration::from_millis(1)).await;
                if let Some(Told::Came(came)) = self.by.told.try_receive() {
                    more(&mut self.did.came);
                    let late = came.saturating_duration_since(awake);
                    self.did.late_us = self.did.late_us.max(micros(late));
                } else {
                    // Another order lets its wait go.
                    self.order(Order::Ping(0)).await;
                    self.told().await;
                    self.told().await;
                }
            }
            What::Wakes => {
                let number = turn.wrapping_add(1);
                ASKED.store(number, SeqCst);
                self.order(Order::Ping(number)).await;
                // The two meet at another moment each time.
                let began = self.timer.now();
                let apart = Duration::from_micros(u64::from(turn % 24));
                while self.timer.now().saturating_duration_since(began) < apart {}
                let length = if turn % 16 == 0 {
                    length
                } else {
                    Duration::ZERO
                };
                // This task waits for the answer from here on, and is woken by it.
                let told = &self.by.told;
                if poll_fn(|cx| Poll::Ready(told.poll_ready(cx)))
                    .await
                    .is_pending()
                {
                    self.sleep(length);
                }
                self.told().await;
            }
            What::Turns => {}
        }
        more(&mut self.did.turns);
    }

    /// Hart 1 works by its own clock, and this hart by its own.
    async fn beside(&mut self, both: Both) {
        self.order(Order::Turns(both.times.into())).await;
        loop {
            let began = self.timer.now();
            while self.timer.now().saturating_duration_since(began) < Duration::from_millis(7) {}
            more(&mut self.did.turns);
            let Some(next) = began.checked_add(Duration::from_millis(11)) else {
                return;
            };
            loop {
                if let Some(Told::Worked(worked, late)) = self.by.told.try_receive() {
                    self.did.late_us = micros(late);
                    self.did.worked_us = worked.as_micros();
                    return;
                }
                let left = next.saturating_duration_since(self.timer.now());
                if left == Duration::ZERO {
                    break;
                }
                let slept = self.sleep(left.saturating_sub(light_sleep::AROUND));
                if self.lost.is_some() {
                    return;
                }
                if !slept {
                    waited(self.timer, left.min(Duration::from_micros(200))).await;
                }
            }
            // The executor feeds the watchdog: a wait that is over at once gives it no turn.
            yield_now().await;
        }
    }
}

/// The record of the last run: its task writes it, and the console's commander, of the same task, reads it.
static DID: [AtomicU32; 18] = [const { AtomicU32::new(0) }; 18];

const fn halves(whole: u64) -> [u32; 2] {
    let [a, b, c, d, e, f, g, h] = whole.to_le_bytes();
    [
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    ]
}

const fn whole([low, high]: [u32; 2]) -> u64 {
    let ([a, b, c, d], [e, f, g, h]) = (low.to_le_bytes(), high.to_le_bytes());
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

fn keep(did: BothDid) {
    let ([s0, s1], [w0, w1], [t0, t1]) = (
        halves(did.slept_us),
        halves(did.worked_us),
        halves(did.took_us),
    );
    let [l0, l1] = did.lost;
    let words = [
        did.turns,
        did.slept,
        s0,
        s1,
        did.held,
        did.busy,
        did.woken,
        l0,
        l1,
        did.wrong,
        did.came,
        did.late_us,
        did.answer_us,
        did.overlaps,
        w0,
        w1,
        t0,
        t1,
    ];
    for (place, word) in DID.iter().zip(words) {
        place.store(word, SeqCst);
    }
}

pub fn last() -> BothDid {
    let [
        turns,
        slept,
        s0,
        s1,
        held,
        busy,
        woken,
        l0,
        l1,
        wrong,
        came,
        late_us,
        answer_us,
        overlaps,
        w0,
        w1,
        t0,
        t1,
    ] = DID.each_ref().map(|word| word.load(SeqCst));
    BothDid {
        turns,
        slept,
        slept_us: whole([s0, s1]),
        held,
        busy,
        woken,
        lost: [l0, l1],
        wrong,
        came,
        late_us,
        answer_us,
        overlaps,
        worked_us: whole([w0, w1]),
        took_us: whole([t0, t1]),
    }
}

/// Do as `both` says, and keep the record of it.
pub async fn turns(
    lent: &mut Lent<'_>,
    by: &mut By,
    both: Both,
    timer: &Timer<'_>,
) -> Result<Option<Reference160Open>, light_sleep::Lost> {
    for count in [&HELD, &OVERLAPS, &LOST, &OVERSLEPT] {
        count.store(0, SeqCst);
    }
    let began = timer.now();
    let Some(kept) = record::Kept::new(Sleep {
        times: both.times,
        for_ms: both.for_ms,
        how: How::Deep,
        alarm_ms: None,
    }) else {
        return Ok(None);
    };
    let mut run = Run {
        kept,
        lent,
        by,
        timer,
        did: BothDid::default(),
        reference: None,
        lost: None,
    };
    if both.what == What::Turns {
        run.beside(both).await;
        if let Some(lost) = run.lost {
            return Err(lost);
        }
    } else {
        for turn in 0..both.times {
            run.turn(both, turn.into()).await;
            if let Some(lost) = run.lost {
                return Err(lost);
            }
            yield_now().await;
        }
    }
    let Run {
        mut did, reference, ..
    } = run;
    did.held = HELD.load(SeqCst);
    did.overlaps = OVERLAPS.load(SeqCst);
    did.lost = [LOST.load(SeqCst), OVERSLEPT.load(SeqCst)];
    did.took_us = timer.now().saturating_duration_since(began).as_micros();
    keep(did);
    Ok(reference)
}
