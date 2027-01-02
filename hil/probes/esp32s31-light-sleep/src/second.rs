//! Hart 1: one task, which does what hart 0 asks of it, in an executor whose hart may be held still.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

use embassy_futures::select::{Either, select};
use oer_ip_espressif_systimer_access_order::Stepped;
use oer_portable_memory_hand_over::{
    AtomicWaker, Rester, Standstill, WakingSpscQueue, WakingSpscReceiver, WakingSpscSender,
};
use oer_portable_memory_placement::pinned;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_composition::{
    Esp32s31,
    secondary::{Alarm1, OnHart1},
    start::SystemClock,
};
use oer_soc_espressif_esp32s31_hal::peripherals::system_timer::SystimerAlarm2;
use oer_soc_espressif_family_platform_executor::{HartAlarm, Raise, Resting, Root, Timer, Waits};

/// The interrupt table's row of its alarm.
pub type Part = Alarm1<SystimerAlarm2>;

oer_soc_espressif_family_contracts_layout::uncached_static! {
    /// Its word that it rests, which hart 0 reads.
    pub static STILL: Standstill<Stepped> = Standstill::new(), for crate::image::Still, in "still";
    /// Whether its task works now: hart 0 looks at it while the hart is held.
    static WORKS: AtomicU32 = AtomicU32::new(0), shared, in "works";
    /// The last question of [`Order::Ping`] that it has served.
    static SERVED: AtomicU32 = AtomicU32::new(0), shared, in "served";
}

pub const WORDS: usize = 16_384;
/// Its own words of the PSRAM: no other hart reads them.
pub type Words = [u32; WORDS];

/// What hart 0 asks of it.
#[derive(Clone, Copy)]
pub enum Order {
    Write(u32),
    Read(u32),
    /// Wait until then, and say when that was; or until the next order.
    At(Instant),
    Ping(u32),
    /// Work three of each ten milliseconds, so often.
    Turns(u32),
}

/// What it answers.
#[derive(Clone, Copy)]
pub enum Told {
    Done,
    Wrong(u32),
    Came(Instant),
    LetGo,
    Pong,
    /// How long it worked, and the latest that a turn began.
    Worked(Duration, Duration),
}

type Notify = AtomicWaker;
pub type Queue<T> = WakingSpscQueue<T, 1, Notify, Notify>;
pub type Sends<T> = WakingSpscSender<'static, T, 1, Notify, Notify>;
pub type Receives<T> = WakingSpscReceiver<'static, T, 1, Notify, Notify>;

/// What it is lent for its run.
pub struct Lent {
    pub alarm: HartAlarm<Esp32s31, 1, crate::image::Alarm1Token>,
    pub rester: Rester<'static, Stepped>,
    pub clock: SystemClock,
    pub orders: Receives<Order>,
    pub told: Sends<Told>,
    pub words: &'static mut Words,
}

pub fn works() -> bool {
    WORKS.shared().load(SeqCst) != 0
}

pub fn served() -> u32 {
    SERVED.shared().load(SeqCst)
}

/// Its run, which has no end.
pub fn run(hart: &mut OnHart1<'_, crate::image::Second>, lent: Lent) -> Lent {
    let Lent {
        alarm,
        rester,
        clock,
        mut orders,
        mut told,
        words,
    } = lent;
    let waits = Waits::new();
    let own = alarm.waits(&waits);
    let timer = own.timer();
    let (alarm, rester) = {
        pinned!(
            serves = async { match serve(timer, clock, &mut orders, &mut told, words).await {} }
        );
        hart.run(
            Resting::of(own, rester, Raise::<Esp32s31, 0>::new()),
            Root::new(serves),
        )
    };
    Lent {
        alarm,
        rester,
        clock,
        orders,
        told,
        words,
    }
}

const fn word(turn: u32, at: u32) -> u32 {
    (turn.wrapping_mul(0x9e37_79b9) ^ at.wrapping_mul(0x85eb_ca6b)).rotate_left(at & 31)
}

async fn serve(
    timer: Timer<'_, Esp32s31, 1>,
    clock: SystemClock,
    orders: &mut Receives<Order>,
    told: &mut Sends<Told>,
    words: &mut Words,
) -> ! {
    loop {
        orders.ready().await;
        let Some(order) = orders.try_receive() else {
            continue;
        };
        WORKS.shared().store(1, SeqCst);
        let answer = match order {
            Order::Write(turn) => {
                for (word_at, at) in words.iter_mut().zip(0..) {
                    *word_at = word(turn, at);
                }
                Told::Done
            }
            Order::Read(turn) => {
                let wrong = words
                    .iter()
                    .zip(0..)
                    .filter(|&(&lies, at)| lies != word(turn, at))
                    .count();
                Told::Wrong(u32::try_from(wrong).unwrap_or(u32::MAX))
            }
            Order::At(at) => {
                WORKS.shared().store(0, SeqCst);
                match select(timer.wait_until(at), orders.ready()).await {
                    Either::First(()) => Told::Came(clock.now()),
                    Either::Second(_) => Told::LetGo,
                }
            }
            Order::Ping(number) => {
                SERVED.shared().store(number, SeqCst);
                Told::Pong
            }
            Order::Turns(times) => {
                let (mut worked, mut late) = (Duration::ZERO, Duration::ZERO);
                let mut due = clock.now();
                for _ in 0..times {
                    WORKS.shared().store(1, SeqCst);
                    let began = clock.now();
                    late = late.max(began.saturating_duration_since(due));
                    while clock.now().saturating_duration_since(began) < Duration::from_millis(3) {}
                    worked = worked.saturating_add(clock.now().saturating_duration_since(began));
                    WORKS.shared().store(0, SeqCst);
                    if let Some(next) = due.checked_add(Duration::from_millis(10)) {
                        due = next;
                        timer.wait_until(next).await;
                    }
                }
                Told::Worked(worked, late)
            }
        };
        WORKS.shared().store(0, SeqCst);
        told.ready().await.send(answer);
    }
}
