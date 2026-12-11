//! The session's book of waits and polls of readiness, counted in place:
//! every counter is a cell of its own, so a wait or a poll touches only
//! its kind's counters. The book as a whole is built once a read, when the
//! host asks for it. Shared by the case C sender and the receive ring's
//! probe (`esp32s31-rx-ring`, `#[path]`).

use core::cell::Cell;

use oer_hil_services_radio_pair::{ReadinessPoll, ReadinessPolls, Wait, Waits};

/// What a counted wait was, by how it ran (the PHY's `Waited`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WaitKind {
    SettleSpun,
    SettleTimed,
    Completion,
    BusBusy,
    Yield,
}

/// Which readiness a poll observed (the PHY's `Polled`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PollKind {
    DcIqReadiness,
    ToneSarReady,
    PwdetReady,
    TxDcReady,
    FrequencyReady,
    RfpllLock,
    BusCommand,
    PbusForceTest,
    SdmStable,
    ChargePumpLock,
}

/// Whether a poll saw the readiness it waited for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Seen {
    Ready,
    NotReady,
}

/// One kind of wait's counters: each saturates.
#[derive(Default)]
struct WaitCells {
    count: Cell<u32>,
    asked_micros: Cell<u32>,
    taken_micros: Cell<u32>,
}

impl WaitCells {
    fn add(&self, asked_micros: u32, taken_micros: u32) {
        self.count.set(self.count.get().saturating_add(1));
        self.asked_micros
            .set(self.asked_micros.get().saturating_add(asked_micros));
        self.taken_micros
            .set(self.taken_micros.get().saturating_add(taken_micros));
    }

    /// The counters, and zeros in their place.
    fn take(&self) -> Wait {
        Wait {
            count: self.count.take(),
            asked_micros: self.asked_micros.take(),
            taken_micros: self.taken_micros.take(),
        }
    }
}

/// One kind of poll's counters: the sums saturate.
#[derive(Default)]
struct PollCells {
    count: Cell<u32>,
    reads: Cell<u32>,
    ready: Cell<u32>,
    taken_micros: Cell<u32>,
    most_reads: Cell<u32>,
    longest_micros: Cell<u32>,
}

impl PollCells {
    fn add(&self, reads: u32, seen: Seen, taken_micros: u32) {
        self.count.set(self.count.get().saturating_add(1));
        self.reads.set(self.reads.get().saturating_add(reads));
        self.ready.set(
            self.ready
                .get()
                .saturating_add(u32::from(seen == Seen::Ready)),
        );
        self.taken_micros
            .set(self.taken_micros.get().saturating_add(taken_micros));
        self.most_reads.set(self.most_reads.get().max(reads));
        self.longest_micros
            .set(self.longest_micros.get().max(taken_micros));
    }

    /// The counters, and zeros in their place.
    fn take(&self) -> ReadinessPoll {
        ReadinessPoll {
            count: self.count.take(),
            reads: self.reads.take(),
            ready: self.ready.take(),
            taken_micros: self.taken_micros.take(),
            most_reads: self.most_reads.take(),
            longest_micros: self.longest_micros.take(),
        }
    }
}

/// The waits and polls since the book was last taken, each kind's
/// counters in cells of their own.
#[derive(Default)]
pub(crate) struct Book {
    settle_spun: WaitCells,
    settle_timed: WaitCells,
    completion: WaitCells,
    bus_busy: WaitCells,
    yields: WaitCells,
    dc_iq_readiness: PollCells,
    tone_sar_ready: PollCells,
    pwdet_ready: PollCells,
    tx_dc_ready: PollCells,
    frequency_ready: PollCells,
    rfpll_lock: PollCells,
    bus_command: PollCells,
    pbus_force_test: PollCells,
    sdm_stable: PollCells,
    charge_pump_lock: PollCells,
}

impl Book {
    /// One wait of `kind`: its kind's counters, no other.
    pub(crate) fn waited(&self, kind: WaitKind, asked_micros: u32, taken_micros: u32) {
        let cells = match kind {
            WaitKind::SettleSpun => &self.settle_spun,
            WaitKind::SettleTimed => &self.settle_timed,
            WaitKind::Completion => &self.completion,
            WaitKind::BusBusy => &self.bus_busy,
            WaitKind::Yield => &self.yields,
        };
        cells.add(asked_micros, taken_micros);
    }

    /// One poll of `kind`: its kind's counters, no other.
    pub(crate) fn polled(&self, kind: PollKind, reads: u32, seen: Seen, taken_micros: u32) {
        let cells = match kind {
            PollKind::DcIqReadiness => &self.dc_iq_readiness,
            PollKind::ToneSarReady => &self.tone_sar_ready,
            PollKind::PwdetReady => &self.pwdet_ready,
            PollKind::TxDcReady => &self.tx_dc_ready,
            PollKind::FrequencyReady => &self.frequency_ready,
            PollKind::RfpllLock => &self.rfpll_lock,
            PollKind::BusCommand => &self.bus_command,
            PollKind::PbusForceTest => &self.pbus_force_test,
            PollKind::SdmStable => &self.sdm_stable,
            PollKind::ChargePumpLock => &self.charge_pump_lock,
        };
        cells.add(reads, seen, taken_micros);
    }

    /// The waits and polls since the last take, and an empty book.
    pub(crate) fn take(&self) -> Waits {
        Waits {
            settle_spun: self.settle_spun.take(),
            settle_timed: self.settle_timed.take(),
            completion: self.completion.take(),
            bus_busy: self.bus_busy.take(),
            yields: self.yields.take(),
            polls: ReadinessPolls {
                dc_iq_readiness: self.dc_iq_readiness.take(),
                tone_sar_ready: self.tone_sar_ready.take(),
                pwdet_ready: self.pwdet_ready.take(),
                tx_dc_ready: self.tx_dc_ready.take(),
                frequency_ready: self.frequency_ready.take(),
                rfpll_lock: self.rfpll_lock.take(),
                bus_command: self.bus_command.take(),
                pbus_force_test: self.pbus_force_test.take(),
                sdm_stable: self.sdm_stable.take(),
                charge_pump_lock: self.charge_pump_lock.take(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_poll_changes_its_kind_s_counters_and_no_other() {
        let book = Book::default();
        book.polled(PollKind::BusCommand, 3, Seen::Ready, 7);
        let expected = Waits {
            polls: ReadinessPolls {
                bus_command: ReadinessPoll {
                    count: 1,
                    reads: 3,
                    ready: 1,
                    taken_micros: 7,
                    most_reads: 3,
                    longest_micros: 7,
                },
                ..ReadinessPolls::default()
            },
            ..Waits::default()
        };
        assert_eq!(book.take(), expected);
    }

    #[test]
    fn one_wait_changes_its_kind_s_counters_and_no_other() {
        let book = Book::default();
        book.waited(WaitKind::Completion, 5, 6);
        let expected = Waits {
            completion: Wait {
                count: 1,
                asked_micros: 5,
                taken_micros: 6,
            },
            ..Waits::default()
        };
        assert_eq!(book.take(), expected);
    }

    #[test]
    fn polls_of_one_kind_add_up_and_keep_their_largest() {
        let book = Book::default();
        book.polled(PollKind::PbusForceTest, 2, Seen::NotReady, 9);
        book.polled(PollKind::PbusForceTest, 5, Seen::Ready, 4);
        assert_eq!(
            book.take().polls.pbus_force_test,
            ReadinessPoll {
                count: 2,
                reads: 7,
                ready: 1,
                taken_micros: 13,
                most_reads: 5,
                longest_micros: 9,
            }
        );
    }

    #[test]
    fn a_take_leaves_an_empty_book() {
        let book = Book::default();
        book.polled(PollKind::SdmStable, 1, Seen::Ready, 1);
        book.waited(WaitKind::Yield, 0, 0);
        let _ = book.take();
        assert_eq!(book.take(), Waits::default());
    }

    #[test]
    fn every_kind_counts_in_counters_of_its_own() {
        let book = Book::default();
        for kind in [
            WaitKind::SettleSpun,
            WaitKind::SettleTimed,
            WaitKind::Completion,
            WaitKind::BusBusy,
            WaitKind::Yield,
        ] {
            book.waited(kind, 1, 1);
        }
        for kind in [
            PollKind::DcIqReadiness,
            PollKind::ToneSarReady,
            PollKind::PwdetReady,
            PollKind::TxDcReady,
            PollKind::FrequencyReady,
            PollKind::RfpllLock,
            PollKind::BusCommand,
            PollKind::PbusForceTest,
            PollKind::SdmStable,
            PollKind::ChargePumpLock,
        ] {
            book.polled(kind, 1, Seen::Ready, 1);
        }
        let one_wait = Wait {
            count: 1,
            asked_micros: 1,
            taken_micros: 1,
        };
        let one_poll = ReadinessPoll {
            count: 1,
            reads: 1,
            ready: 1,
            taken_micros: 1,
            most_reads: 1,
            longest_micros: 1,
        };
        assert_eq!(
            book.take(),
            Waits {
                settle_spun: one_wait,
                settle_timed: one_wait,
                completion: one_wait,
                bus_busy: one_wait,
                yields: one_wait,
                polls: ReadinessPolls {
                    dc_iq_readiness: one_poll,
                    tone_sar_ready: one_poll,
                    pwdet_ready: one_poll,
                    tx_dc_ready: one_poll,
                    frequency_ready: one_poll,
                    rfpll_lock: one_poll,
                    bus_command: one_poll,
                    pbus_force_test: one_poll,
                    sdm_stable: one_poll,
                    charge_pump_lock: one_poll,
                },
            }
        );
    }

    #[test]
    fn the_sums_saturate() {
        let book = Book::default();
        book.waited(WaitKind::SettleSpun, u32::MAX, u32::MAX);
        book.waited(WaitKind::SettleSpun, 1, 1);
        let taken = book.take().settle_spun;
        assert_eq!(
            (taken.count, taken.asked_micros, taken.taken_micros),
            (2, u32::MAX, u32::MAX)
        );
    }
}
