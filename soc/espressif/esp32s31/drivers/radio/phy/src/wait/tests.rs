mod delays {
    use core::{
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use std::vec::Vec;

    use crate::wait::test_clock::VirtualClock;
    use oer_portable_time_contracts_clock::Clock;
    use oer_portable_time_values::{Duration, Instant};

    use super::super::{
        Kind, PollSpan, Polled, Seen, delay,
        poll::{BoundedPoll, Holds, Sampled},
    };
    use crate::record::{ExhaustedWait, PhyRecord, Transaction, WaitSite};

    /// The site the cases' waits name.
    const SITE: WaitSite = WaitSite::WakeFrequencyReady;

    fn poll<F: core::future::Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn a_short_settle_completes_at_once_without_the_timer() {
        let mut record = PhyRecord::CLEAN;
        let clock: VirtualClock = VirtualClock::new();
        assert_eq!(
            poll(pin!(delay(
                &clock,
                Kind::Settle,
                Duration::from_micros(20),
                &mut record,
                SITE
            ))),
            Poll::Ready(Ok(()))
        );
        // Spun at the first poll: its twenty microseconds passed on the
        // counter, and no deadline was armed.
        assert!(clock.now() >= Instant::from_micros(20));
        assert_eq!(clock.next_deadline(), None);
    }

    #[test]
    fn backoff_and_long_settles_wait_on_the_timer_from_the_call() {
        let mut record = PhyRecord::CLEAN;
        for (kind, micros) in [(Kind::Settle, 21), (Kind::Completion, 1)] {
            let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(100));
            let mut wait = pin!(delay(
                &clock,
                kind,
                Duration::from_micros(micros),
                &mut record,
                SITE
            ));
            clock.advance(Duration::from_micros(micros - 1)).unwrap();
            assert_eq!(poll(wait.as_mut()), Poll::Pending);
            assert_eq!(
                clock.next_deadline(),
                Some(Instant::from_micros(100 + micros))
            );
            clock.advance(Duration::from_micros(1)).unwrap();
            assert_eq!(poll(wait.as_mut()), Poll::Ready(Ok(())));
            // Timed, not spun: the clock stands where the test moved it.
            assert_eq!(clock.now(), Instant::from_micros(100 + micros));
        }
    }

    #[test]
    fn a_deadline_past_the_timer_range_is_refused() {
        let mut record = PhyRecord::CLEAN;
        let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(u64::MAX - 1));
        {
            let mut wait = pin!(delay(
                &clock,
                Kind::Completion,
                Duration::from_micros(2),
                &mut record,
                SITE
            ));
            assert_eq!(
                poll(wait.as_mut()),
                Poll::Ready(Err(crate::fault::PhyFault))
            );
        }
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: SITE,
                transaction: Transaction::DeadlineRefused,
            }),
            "the refusal is in the record, at its site"
        );
        assert_eq!(record.count(), 1);
    }

    /// A tally that keeps every wait and every poll it is told of.
    #[derive(Default)]
    struct Kept(
        core::cell::RefCell<Vec<(super::super::Waited, Duration, Duration)>>,
        core::cell::RefCell<Vec<(Polled, u32, Seen, PollSpan)>>,
    );

    impl super::super::WaitTally for Kept {
        const COUNTS: bool = true;
        fn waited(&self, kind: super::super::Waited, asked: Duration, taken: Duration) {
            self.0.borrow_mut().push((kind, asked, taken));
        }
        fn polled(&self, kind: Polled, reads: u32, ready: Seen, taken: PollSpan) {
            self.1.borrow_mut().push((kind, reads, ready, taken));
        }
    }

    #[test]
    fn a_counted_timer_names_each_wait_with_what_it_asked_and_took() {
        let mut record = PhyRecord::CLEAN;
        use super::super::{PhyTimer, Waited};
        let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(100));
        let kept = Kept::default();
        let timer = PhyTimer::counted(&clock, &clock, &kept);
        assert_eq!(
            poll(pin!(delay(
                &timer,
                Kind::Settle,
                Duration::from_micros(20),
                &mut record,
                SITE
            ))),
            Poll::Ready(Ok(()))
        );
        for (kind, micros, late) in [(Kind::Settle, 21, 4), (Kind::Completion, 1, 2)] {
            let mut wait = pin!(delay(
                &timer,
                kind,
                Duration::from_micros(micros),
                &mut record,
                SITE
            ));
            assert_eq!(poll(wait.as_mut()), Poll::Pending);
            clock.advance(Duration::from_micros(micros + late)).unwrap();
            assert_eq!(poll(wait.as_mut()), Poll::Ready(Ok(())));
        }
        assert_eq!(
            *kept.0.borrow(),
            [
                // The spin samples the counter, a microsecond a read: its
                // twenty microseconds and the read that saw them.
                (Waited::SettleSpun, 20, 21),
                (Waited::SettleTimed, 21, 25),
                (Waited::Completion, 1, 3),
            ]
            .map(|(kind, asked, taken)| (
                kind,
                Duration::from_micros(asked),
                Duration::from_micros(taken)
            ))
        );
    }

    #[test]
    fn a_refused_wait_is_not_counted() {
        let mut record = PhyRecord::CLEAN;
        let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(u64::MAX - 1));
        let kept = Kept::default();
        let timer = super::super::PhyTimer::counted(&clock, &clock, &kept);
        assert_eq!(
            poll(pin!(delay(
                &timer,
                Kind::Completion,
                Duration::from_micros(2),
                &mut record,
                SITE
            ))),
            Poll::Ready(Err(crate::fault::PhyFault))
        );
        assert!(kept.0.borrow().is_empty());
    }

    /// What a bounded poll does, in its order.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Did {
        Held,
        Sampled,
    }

    /// A poll of three samples with the hold at `holds`, its sample `answering` the
    /// first to answer, if any: what it did and how it ended.
    fn bounded(holds: Holds, answering: Option<u32>) -> (Vec<Did>, Sampled<u32>) {
        let did = core::cell::RefCell::new(Vec::new());
        let mut taken = 0;
        let poll = BoundedPoll::constant::<3>(super::super::SETTLE_TWO_MICROS, holds);
        let Ok(sampled) = poll.run_held(
            |hold| {
                assert_eq!(hold, super::super::SETTLE_TWO_MICROS);
                did.borrow_mut().push(Did::Held);
            },
            || {
                did.borrow_mut().push(Did::Sampled);
                taken += 1;
                Ok::<_, core::convert::Infallible>((Some(taken) == answering).then_some(taken))
            },
        );
        // Whether a sample answers or not, the loop holds as long as the poll says
        // where none does, and never longer.
        let held = did.borrow().iter().filter(|did| **did == Did::Held).count();
        let held = Duration::from_micros(2 * held as u64);
        if sampled.answer.is_none() {
            assert_eq!(held, poll.longest(), "{holds:?}");
        } else {
            assert!(held <= poll.longest(), "{holds:?}");
        }
        (did.into_inner(), sampled)
    }

    #[test]
    fn a_bounded_poll_holds_where_it_says_and_as_long_as_it_says() {
        use Did::{Held as H, Sampled as S};
        let none = Sampled {
            answer: None,
            reads: 3,
        };
        let at = |sample| Sampled {
            answer: Some(sample),
            reads: sample,
        };
        for (holds, answering, did, ended) in [
            (Holds::Before, None, std::vec![H, S, H, S, H, S], none),
            (Holds::Before, Some(1), std::vec![H, S], at(1)),
            (Holds::Before, Some(3), std::vec![H, S, H, S, H, S], at(3)),
            (Holds::After, None, std::vec![S, H, S, H, S, H], none),
            (Holds::After, Some(1), std::vec![S], at(1)),
            (Holds::After, Some(3), std::vec![S, H, S, H, S], at(3)),
            (Holds::Between, None, std::vec![S, H, S, H, S], none),
            (Holds::Between, Some(1), std::vec![S], at(1)),
            (Holds::Between, Some(3), std::vec![S, H, S, H, S], at(3)),
        ] {
            assert_eq!(
                bounded(holds, answering),
                (did, ended),
                "{holds:?} {answering:?}"
            );
        }
    }

    #[test]
    fn a_sample_s_failure_ends_a_bounded_poll_at_once_and_is_not_told() {
        let clock: VirtualClock = VirtualClock::new();
        let kept = Kept::default();
        let timer = super::super::PhyTimer::counted(&clock, &clock, &kept);
        let poll = BoundedPoll::constant::<3>(super::super::SETTLE_TWO_MICROS, Holds::After);
        let mut samples = 0;
        let ended = poll.tallied(&timer, Polled::RfpllLock, || {
            samples += 1;
            if samples == 2 {
                Err("the bus")
            } else {
                Ok(None::<()>)
            }
        });
        assert_eq!((ended, samples), (Err("the bus"), 2));
        assert!(kept.1.borrow().is_empty());
    }

    #[test]
    fn a_bounded_poll_is_told_once_with_its_reads_and_its_time() {
        let clock: VirtualClock = VirtualClock::new();
        let kept = Kept::default();
        let timer = super::super::PhyTimer::counted(&clock, &clock, &kept);
        let poll = BoundedPoll::constant::<3>(super::super::SETTLE_TWO_MICROS, Holds::Between);
        let Ok(sampled) = poll.tallied(&timer, Polled::FrequencyReady, || {
            Ok::<_, core::convert::Infallible>(None::<()>)
        });
        assert_eq!(sampled.seen(), Seen::NotReady);
        // Each sample of the counter is a microsecond: the poll's start, then three for each
        // of the two holds (its start, one short of its limit, the one at it).
        assert_eq!(
            *kept.1.borrow(),
            [(
                Polled::FrequencyReady,
                3,
                Seen::NotReady,
                PollSpan::from_micros(7)
            )]
        );
        // One that the second sample answers: its reads, its one hold and the start.
        let mut samples = 0;
        let Ok(sampled) = poll.tallied(&timer, Polled::RfpllLock, || {
            samples += 1;
            Ok::<_, core::convert::Infallible>((samples == 2).then_some(()))
        });
        assert_eq!(sampled.seen(), Seen::Ready);
        assert_eq!(
            kept.1.borrow().last(),
            Some(&(Polled::RfpllLock, 2, Seen::Ready, PollSpan::from_micros(4)))
        );
    }
}
