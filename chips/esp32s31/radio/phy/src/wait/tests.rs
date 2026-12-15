mod delays {
    use core::{
        cell::Cell,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use std::vec::Vec;

    use crate::wait::test_clock::VirtualClock;
    use oer_portable_clock::Clock;
    use oer_portable_time::{Duration, Instant};

    use super::super::{Kind, delay};
    use crate::record::{ExhaustedWait, PhyRecord, Transaction, WaitSite};

    /// The site the cases' waits name.
    const SITE: WaitSite = WaitSite::ChannelMacIdle;

    fn poll<F: core::future::Future>(future: core::pin::Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn a_short_settle_completes_at_once_without_the_timer() {
        let mut record = PhyRecord::CLEAN;
        let clock: VirtualClock = VirtualClock::new();
        assert_eq!(
            poll(pin!(delay(&clock, Kind::Settle, 20, &mut record, SITE))),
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
            let mut wait = pin!(delay(&clock, kind, micros, &mut record, SITE));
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
            let mut wait = pin!(delay(&clock, Kind::Completion, 2, &mut record, SITE));
            assert_eq!(
                poll(wait.as_mut()),
                Poll::Ready(Err(super::super::PhyWaitRefused::Deadline))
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

    /// A tally that keeps every wait it is told of.
    #[derive(Default)]
    struct Kept(
        core::cell::RefCell<Vec<(super::super::Waited, u64, u64)>>,
        core::cell::RefCell<Vec<(super::super::Polled, u32, super::super::Seen, u64)>>,
    );

    impl super::super::WaitTally for Kept {
        const COUNTS: bool = true;
        fn waited(&self, kind: super::super::Waited, asked: u64, taken: u64) {
            self.0.borrow_mut().push((kind, asked, taken));
        }
        fn polled(
            &self,
            kind: super::super::Polled,
            reads: u32,
            ready: super::super::Seen,
            taken: u64,
        ) {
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
            poll(pin!(delay(&timer, Kind::Settle, 20, &mut record, SITE))),
            Poll::Ready(Ok(()))
        );
        for (kind, micros, late) in [(Kind::Settle, 21, 4), (Kind::Completion, 1, 2)] {
            let mut wait = pin!(delay(&timer, kind, micros, &mut record, SITE));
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
        );
    }

    #[test]
    fn a_refused_wait_is_not_counted() {
        let mut record = PhyRecord::CLEAN;
        let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(u64::MAX - 1));
        let kept = Kept::default();
        let timer = super::super::PhyTimer::counted(&clock, &clock, &kept);
        assert_eq!(
            poll(pin!(delay(&timer, Kind::Completion, 2, &mut record, SITE))),
            Poll::Ready(Err(super::super::PhyWaitRefused::Deadline))
        );
        assert!(kept.0.borrow().is_empty());
    }

    #[test]
    fn a_counted_poll_names_its_kind_reads_readiness_and_time() {
        use super::super::{PhyTimer, Polled, polled};
        let clock: VirtualClock = VirtualClock::starting_at(Instant::from_micros(100));
        let kept = Kept::default();
        let timer = PhyTimer::counted(&clock, &clock, &kept);
        let result = polled(
            &timer,
            Polled::PwdetReady,
            || {
                clock.advance(Duration::from_micros(7)).unwrap();
                5_u32
            },
            |reads| Some((*reads, super::super::Seen::Ready)),
        );
        assert_eq!(result, 5, "the poll's own result comes back unchanged");
        let unnamed = polled(&timer, Polled::DcIqReadiness, || 9_u32, |_| None);
        assert_eq!(unnamed, 9);
        polled(
            &timer,
            Polled::ToneSarReady,
            || (),
            |()| Some((1, super::super::Seen::NotReady)),
        );
        assert_eq!(
            *kept.1.borrow(),
            [
                (Polled::PwdetReady, 5, super::super::Seen::Ready, 7),
                (Polled::ToneSarReady, 1, super::super::Seen::NotReady, 0),
            ],
            "a poll whose result names no reads is not counted"
        );
        assert!(kept.0.borrow().is_empty(), "a poll is not a wait");
    }

    /// A clock whose every read is counted, under a tally that does not count.
    struct Watched(Cell<u32>);

    impl Clock for Watched {
        fn now(&self) -> Instant {
            self.0.set(self.0.get() + 1);
            Instant::EPOCH
        }
    }

    impl super::super::WaitTally for Watched {
        const COUNTS: bool = false;
        fn waited(&self, _: super::super::Waited, _: u64, _: u64) {}
        fn polled(&self, _: super::super::Polled, _: u32, _: super::super::Seen, _: u64) {}
    }

    #[test]
    fn an_uncounted_poll_reads_no_clock() {
        use super::super::{Polled, polled};
        let clock = Watched(Cell::new(0));
        let mut seen = false;
        let result = polled(
            &clock,
            Polled::DcIqReadiness,
            || 3_u8,
            |_| {
                seen = true;
                Some((1, super::super::Seen::Ready))
            },
        );
        assert_eq!(result, 3);
        assert_eq!(clock.0.get(), 0);
        assert!(!seen, "an uncounted poll does not ask what it read");
    }
}
