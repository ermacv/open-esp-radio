//! A run of the transmit queues ([`service::QueueRun`]) apart
//! from its hardware: the lanes the request names, and the counts of how
//! their frames ended.
use oer_hil_services_radio_pair as service;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::{U8, U16};
use service::{LaneEnds, Order, QUEUE_REPEATS, QueueRun, Refusal};

/// A transmit queue and the contention its frame is published with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Lane {
    pub(crate) queue: Index<8>,
    pub(crate) aifsn: U8<4>,
    pub(crate) backoff: U16<10>,
    pub(crate) lifetime: U16<12>,
    pub(crate) scheduler: U8<4>,
    pub(crate) packet: U8<4>,
}

impl Lane {
    fn of(
        lane: service::Lane,
        lifetime: U16<12>,
        priorities: service::Priorities,
    ) -> Result<Self, Refusal> {
        let refused = Refusal::NoSuchQueue;
        if lane.aifsn == 0 {
            return Err(refused);
        }
        Ok(Self {
            queue: Index::new(usize::from(lane.queue)).map_err(|_| refused)?,
            aifsn: U8::new(lane.aifsn).map_err(|_| refused)?,
            backoff: U16::new(lane.backoff).map_err(|_| refused)?,
            lifetime,
            scheduler: U8::new(priorities.scheduler).map_err(|_| refused)?,
            packet: U8::new(priorities.packet).map_err(|_| refused)?,
        })
    }
}

/// The lanes of `request`.
///
/// # Errors
///
/// [`Refusal::NoSuchQueue`]: a value outside its range, no repeat or too
/// many, or one queue against itself.
pub(crate) fn lanes(request: &QueueRun) -> Result<(Lane, Option<Lane>), Refusal> {
    if !(1..=QUEUE_REPEATS).contains(&request.repeats) {
        return Err(Refusal::NoSuchQueue);
    }
    let [own, other] = request.priorities;
    let lifetime = U16::new(request.lifetime_tu).map_err(|_| Refusal::NoSuchQueue)?;
    let lane = Lane::of(request.lane, lifetime, own)?;
    let against = request
        .against
        .map(|lane| Lane::of(lane, lifetime, other))
        .transpose()?;
    if against.is_some_and(|against| against.queue == lane.queue) {
        return Err(Refusal::NoSuchQueue);
    }
    Ok((lane, against))
}

/// Whether a queue's VALID was still set at its stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AtStop {
    Valid,
    Clear,
}

/// Whether the MAC's completion interrupt had risen when a completion was
/// seen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Interrupt {
    Risen,
    Silent,
}

/// What a completion's status and detail say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status {
    /// Both zero: the frame was sent.
    Sent,
    /// Another end.
    Other,
}

/// How a lane's frame ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ended {
    /// Its completion bit rose: seen in poll `poll`, `micros` after the
    /// frame could leave.
    Completed {
        poll: u32,
        micros: u32,
        interrupt: Interrupt,
        status: Status,
    },
    /// Its collision bit rose, and no completion.
    Collided(AtStop),
    /// Its timeout bit rose, and neither of the two.
    TimedOut(AtStop, u32),
    /// Nothing rose within the bound.
    Silent(AtStop),
}

/// `ended` counted into its lane's `ends`.
pub(crate) fn count(ends: &mut LaneEnds, ended: &Ended) {
    let stop = match ended {
        Ended::Completed {
            micros,
            interrupt,
            status,
            ..
        } => {
            ends.shortest_micros = if ends.completed == 0 {
                *micros
            } else {
                ends.shortest_micros.min(*micros)
            };
            ends.otherwise = ends
                .otherwise
                .saturating_add(u16::from(*status == Status::Other));
            ends.longest_micros = ends.longest_micros.max(*micros);
            ends.completed = ends.completed.saturating_add(1);
            ends.interrupted = ends
                .interrupted
                .saturating_add(u16::from(*interrupt == Interrupt::Risen));
            return;
        }
        Ended::Collided(stop) => {
            ends.collided = ends.collided.saturating_add(1);
            stop
        }
        Ended::TimedOut(stop, micros) => {
            ends.shortest_edge_micros = if ends.timed_out == 0 {
                *micros
            } else {
                ends.shortest_edge_micros.min(*micros)
            };
            ends.longest_edge_micros = ends.longest_edge_micros.max(*micros);
            ends.timed_out = ends.timed_out.saturating_add(1);
            stop
        }
        Ended::Silent(stop) => {
            ends.silent = ends.silent.saturating_add(1);
            stop
        }
    };
    ends.valid_at_stop = ends
        .valid_at_stop
        .saturating_add(u16::from(*stop == AtStop::Valid));
}

/// Which of one repeat's two frames ended first, counted into `order`.
pub(crate) fn first(order: &mut Order, lane: &Ended, against: &Ended) {
    let cell = match (lane, against) {
        (Ended::Completed { poll: lane, .. }, Ended::Completed { poll: against, .. }) => {
            match lane.cmp(against) {
                core::cmp::Ordering::Less => &mut order.lane,
                core::cmp::Ordering::Greater => &mut order.against,
                core::cmp::Ordering::Equal => &mut order.together,
            }
        }
        _ => &mut order.neither,
    };
    *cell = cell.saturating_add(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANE: service::Lane = service::Lane {
        queue: 4,
        aifsn: 1,
        backoff: 0,
    };
    const REQUEST: QueueRun = QueueRun {
        lane: LANE,
        against: Some(service::Lane { queue: 0, ..LANE }),
        repeats: QUEUE_REPEATS,
        lifetime_tu: 40,
        channel: service::ChannelStays::Free,
        loser: service::Loser::Stopped,
        priorities: [service::Priorities::ONE; 2],
    };

    fn completed(poll: u32, micros: u32) -> Ended {
        Ended::Completed {
            poll,
            micros,
            interrupt: Interrupt::Risen,
            status: Status::Sent,
        }
    }

    #[test]
    fn a_run_names_lanes_the_hardware_has() {
        let (lane, against) = lanes(&REQUEST).expect("in range");
        assert_eq!(lane.queue.get(), 4);
        assert_eq!(against.expect("named").queue.get(), 0);
        let with = |lane| QueueRun { lane, ..REQUEST };
        for refused in [
            with(service::Lane { queue: 8, ..LANE }),
            with(service::Lane { aifsn: 0, ..LANE }),
            with(service::Lane { aifsn: 16, ..LANE }),
            with(service::Lane {
                backoff: 1_024,
                ..LANE
            }),
            // One queue against itself.
            with(service::Lane { queue: 0, ..LANE }),
            QueueRun {
                repeats: 0,
                ..REQUEST
            },
            QueueRun {
                repeats: QUEUE_REPEATS + 1,
                ..REQUEST
            },
        ] {
            assert_eq!(lanes(&refused), Err(Refusal::NoSuchQueue), "{refused:?}");
        }
        for taken in [
            with(service::Lane { queue: 7, ..LANE }),
            with(service::Lane {
                aifsn: 15,
                backoff: 1_023,
                ..LANE
            }),
            QueueRun {
                against: None,
                repeats: 1,
                ..REQUEST
            },
        ] {
            assert!(lanes(&taken).is_ok(), "{taken:?}");
        }
    }

    #[test]
    fn a_lane_counts_each_end_once() {
        let mut ends = LaneEnds::default();
        for ended in [
            completed(3, 240),
            completed(2, 200),
            Ended::Completed {
                poll: 9,
                micros: 900,
                interrupt: Interrupt::Silent,
                status: Status::Other,
            },
            Ended::Collided(AtStop::Valid),
            Ended::TimedOut(AtStop::Clear, 70),
            Ended::Silent(AtStop::Valid),
        ] {
            count(&mut ends, &ended);
        }
        assert_eq!(
            ends,
            LaneEnds {
                completed: 3,
                collided: 1,
                timed_out: 1,
                silent: 1,
                valid_at_stop: 2,
                interrupted: 2,
                shortest_micros: 200,
                longest_micros: 900,
                shortest_edge_micros: 70,
                longest_edge_micros: 70,
                otherwise: 1,
                ..LaneEnds::default()
            }
        );
    }

    #[test]
    fn the_order_is_told_only_of_two_completions() {
        let mut order = Order::default();
        first(&mut order, &completed(1, 0), &completed(2, 0));
        first(&mut order, &completed(5, 0), &completed(2, 0));
        first(&mut order, &completed(6, 0), &completed(2, 0));
        first(&mut order, &completed(2, 0), &completed(2, 0));
        first(&mut order, &completed(1, 0), &Ended::Silent(AtStop::Clear));
        assert_eq!(
            order,
            Order {
                lane: 1,
                against: 2,
                together: 1,
                neither: 1,
            }
        );
    }
}
