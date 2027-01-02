//! The host's commands on the application's level: the console's task asks the data's level and the network
//! for what each has of an answer, and puts the answer together.

use oer_hil_agent::{
    lent,
    serve::{Ran, Run, Unanswered},
};
use oer_hil_services_wifi_port::{
    self as service, Agreed, BroughtUp, BssStarted, Category, ChannelWatched, Command, Disturbed,
    Ending, Forged, GroupHeard, GroupSent, InterfaceEnded, Joined, Leave, Left, LinesTaken,
    Listening, Long, MemoryWatched, Moved, MovedUnder, Next, Pace, PowerModeSet, Probed, RateSet,
    Received, Refusal, Reinstalled, Relayed, Relays, Renewed, Sent, Settled, Stopped, Taken,
};
use oer_portable_memory_hand_over::{AtomicWaker, WakingSpscSender, exchange::LetGo};

use crate::ask::{Ask, Own, Reply, Settling, To, Turn};
use crate::image::{Answer, DataNotify};
use crate::network::{Came, Offer, Order, Said};

/// The console's end of the port and of the network, one command at a time, and its word to the future that
/// ends the program.
pub(crate) struct Owner {
    pub(crate) radio: lent::Line<'static, 'static, Ask, Reply, DataNotify>,
    pub(crate) network: lent::Line<'static, 'static, Order, Said>,
    /// Where the host's answer lies until the next one's.
    pub(crate) answer: &'static mut Answer,
    pub(crate) ends: WakingSpscSender<'static, service::Way, 1, AtomicWaker, AtomicWaker>,
}

/// What a step came to: the refusal goes to the host.
type Step<T> = Result<Result<T, Refusal>, Unanswered>;

/// The value of a step, or its refusal as the command's answer.
macro_rules! step {
    ($step:expr, $refused:expr) => {
        match $step {
            Ok(value) => value,
            Err(refusal) => return Ok($refused(refusal)),
        }
    };
}

impl Reply {
    /// Why an answer that is none was given.
    const fn refusal(&self) -> Refusal {
        match self {
            Self::Refused(refusal) => *refusal,
            _ => Refusal::StepFailed,
        }
    }
}

impl Owner {
    async fn radio(&mut self, ask: Ask) -> Result<&Reply, Unanswered> {
        self.radio.call(ask).await.map_err(|LetGo(())| Unanswered)
    }

    async fn network(&mut self, order: Order) -> Result<Said, Unanswered> {
        let said = self.network.call(order).await;
        said.copied().map_err(|LetGo(())| Unanswered)
    }

    /// Frames for `to` wait in the network: the radio counts what settles from here on.
    async fn offers(
        &mut self,
        to: To,
        (first, frames, long, pace, category): (u16, u16, Long, Pace, Category),
    ) -> Step<()> {
        if !(1..=service::MOST_FRAMES).contains(&frames) {
            return Ok(Err(Refusal::Frames));
        }
        let address = match self.radio(Ask::Begins(to)).await? {
            Reply::Began(address) => *address,
            other => return Ok(Err(other.refusal())),
        };
        let offer = Offer {
            to,
            address,
            first,
            frames,
            long,
            pace,
            category,
        };
        let _done = self.network(Order::Offer(offer)).await?;
        Ok(Ok(()))
    }

    /// The same at once and of best effort.
    async fn offers_at_once(&mut self, to: u8, first: u16, frames: u16) -> Step<()> {
        let frames = (
            first,
            frames,
            Long::Short,
            Pace::AtOnce,
            Category::BestEffort,
        );
        self.offers(To::Peer(to), frames).await
    }

    /// Wait until `chains` settled. Of what does not, nothing waits any more.
    async fn settles(&mut self, chains: u16) -> Step<Settling> {
        let settling = match self.radio(Ask::Settles(chains)).await? {
            Reply::Settled(settling) => *settling,
            other => return Ok(Err(other.refusal())),
        };
        if !matches!(settling, Settling::Settled(_)) {
            let _done = self.network(Order::Withdraw).await?;
        }
        Ok(Ok(settling))
    }

    async fn send(&mut self, asked: &service::Send) -> Result<Sent, Unanswered> {
        let frames = (
            asked.first,
            asked.frames,
            asked.long,
            asked.pace,
            asked.category,
        );
        step!(
            self.offers(To::Peer(asked.to), frames).await?,
            Sent::Refused
        );
        Ok(
            match step!(self.settles(asked.frames).await?, Sent::Refused) {
                Settling::Settled(settled) => Sent::Sent(settled),
                Settling::Hung(settled) => Sent::Hung(settled),
                Settling::NeedsStop(settled) => Sent::NeedsStop(settled),
            },
        )
    }

    /// The MAC is disturbed once half of the frames settled.
    async fn send_without_an_end(
        &mut self,
        asked: service::SendWithoutAnEnd,
    ) -> Result<Sent, Unanswered> {
        step!(
            self.offers_at_once(asked.to, 0, asked.frames).await?,
            Sent::Refused
        );
        let half = step!(self.settles(asked.frames / 2).await?, Sent::Refused);
        let ended = match half {
            Settling::Settled(_) => {
                let disturb = Ask::Disturb(service::Disturbance::NoEnd);
                if let Reply::Refused(refusal) = self.radio(disturb).await? {
                    return Ok(Sent::Refused(*refusal));
                }
                step!(self.settles(asked.frames).await?, Sent::Refused)
            }
            Settling::Hung(_) | Settling::NeedsStop(_) => half,
        };
        Ok(match ended {
            Settling::Settled(settled) => Sent::Sent(settled),
            Settling::Hung(settled) => Sent::Hung(settled),
            Settling::NeedsStop(settled) => Sent::NeedsStop(settled),
        })
    }

    /// Nobody acknowledges a frame to the group, and no rate controller learns of one.
    async fn send_group(&mut self, asked: &service::SendGroup) -> Result<GroupSent, Unanswered> {
        let frames = (
            asked.first,
            asked.frames,
            Long::Short,
            asked.pace,
            Category::BestEffort,
        );
        step!(self.offers(To::Group, frames).await?, GroupSent::Refused);
        if let Some(beside) = asked.beside {
            let address = match self.radio(Ask::Begins(To::Peer(beside.to))).await? {
                Reply::Began(address) => *address,
                other => return Ok(GroupSent::Refused(other.refusal())),
            };
            let offer = Offer {
                to: To::Peer(beside.to),
                address,
                first: 0,
                frames: u16::MAX,
                long: Long::Short,
                pace: Pace::AtOnce,
                category: beside.category,
            };
            let _done = self.network(Order::Beside(offer)).await?;
        }
        if !matches!(self.network(Order::Written).await?, Said::Done) {
            return Ok(GroupSent::Hung);
        }
        Ok(match self.radio(Ask::GroupWent).await? {
            Reply::GroupWent { ends } => GroupSent::Sent {
                ends: u16::try_from(*ends).unwrap_or(u16::MAX),
            },
            Reply::Hung => GroupSent::Hung,
            other => GroupSent::Refused(other.refusal()),
        })
    }

    /// The link ends while a chain of the frames asked for is on the air: behind the pass in which a
    /// chain settled the next one is out.
    async fn leave(&mut self, asked: &Leave) -> Result<Left, Unanswered> {
        let offered = self.offers_at_once(asked.at, asked.first, asked.frames);
        step!(offered.await?, Left::Refused);
        let ask = Ask::Leave {
            at: asked.at,
            behind: asked.frames / 2,
        };
        let left = match self.radio(ask).await? {
            Reply::Left {
                settled,
                on_the_air,
            } => Left::Left {
                settled: *settled,
                on_the_air: *on_the_air,
            },
            Reply::Settled(Settling::NeedsStop(settled)) => Left::NeedsStop(*settled),
            Reply::Settled(Settling::Hung(settled) | Settling::Settled(settled)) => {
                Left::Hung(*settled)
            }
            other => Left::Refused(other.refusal()),
        };
        let _done = self.network(Order::Withdraw).await?;
        if matches!(left, Left::Left { .. }) {
            let gone = Order::Peer {
                at: asked.at,
                is: None,
            };
            let _done = self.network(gone).await?;
        }
        Ok(left)
    }

    /// One interface ends while frames go to a peer of the other.
    async fn end_interface(
        &mut self,
        asked: &service::EndInterface,
    ) -> Result<InterfaceEnded, Unanswered> {
        let offered = self.offers_at_once(asked.beside, asked.first, asked.frames);
        step!(offered.await?, InterfaceEnded::Refused);
        let ask = Ask::EndInterface {
            of: asked.of,
            behind: asked.frames / 2,
        };
        let micros = match self.radio(ask).await? {
            Reply::Ended { micros } => *micros,
            Reply::Hung | Reply::Settled(_) => {
                let _done = self.network(Order::Withdraw).await?;
                return Ok(InterfaceEnded::Hung);
            }
            other => return Ok(InterfaceEnded::Refused(other.refusal())),
        };
        for at in crate::role::peers_of(asked.of) {
            let _done = self.network(Order::Peer { at, is: None }).await?;
        }
        let settled = step!(self.settles(asked.frames).await?, InterfaceEnded::Refused);
        Ok(match settled {
            Settling::Settled(settled) => InterfaceEnded::Ended { settled, micros },
            Settling::Hung(_) | Settling::NeedsStop(_) => InterfaceEnded::Hung,
        })
    }

    /// The radio away and back in each round while half of its frames are to go.
    async fn move_under(&mut self, asked: &service::MoveUnder) -> Result<MovedUnder, Unanswered> {
        crate::work::computes(asked.computes_micros);
        let moved = self.moves_in_rounds(asked).await;
        crate::work::computes(0);
        moved
    }

    async fn moves_in_rounds(
        &mut self,
        asked: &service::MoveUnder,
    ) -> Result<MovedUnder, Unanswered> {
        let mut all = Settled::default();
        let (mut longest, mut deaf, mut unheard) = (0, service::Span::NONE, 0_u16);
        for round in 0..u16::from(asked.rounds) {
            let first = asked.first.wrapping_add(round.wrapping_mul(asked.frames));
            let offered = self.offers_at_once(asked.to, first, asked.frames);
            step!(offered.await?, MovedUnder::Refused);
            let ask = Ask::MoveUnder {
                away: asked.away,
                home: asked.home,
                behind: asked.frames / 2,
            };
            match self.radio(ask).await? {
                Reply::CameBack {
                    shut_micros,
                    tuned_micros: [there, back],
                } => {
                    longest = longest.max(*shut_micros);
                    deaf = deaf.and(*there).and(*back);
                }
                Reply::Refused(refusal) => return Ok(MovedUnder::Refused(*refusal)),
                _ => {
                    let _done = self.network(Order::Withdraw).await?;
                    return Ok(MovedUnder::Hung);
                }
            }
            match step!(self.settles(asked.frames).await?, MovedUnder::Refused) {
                Settling::Settled(settled) => {
                    // No more than went before it left.
                    if settled.acknowledged <= asked.frames / 2 {
                        unheard = unheard.saturating_add(1);
                    }
                    all = sum(&all, &settled);
                }
                Settling::Hung(_) | Settling::NeedsStop(_) => return Ok(MovedUnder::Hung),
            }
        }
        Ok(MovedUnder::Moved {
            settled: all,
            shut_micros: longest,
            deaf,
            unheard,
            taken_back: match self.radio(Ask::Took).await? {
                Reply::Took(took) => took.taken_back,
                other => return Ok(MovedUnder::Refused(other.refusal())),
            },
        })
    }

    /// Away again and again, with a few frames behind each return.
    async fn nap(&mut self, asked: &service::Nap) -> Result<service::Napped, Unanswered> {
        crate::work::computes(asked.computes_micros);
        let napped = self.naps(asked).await;
        crate::work::computes(0);
        napped
    }

    async fn naps(&mut self, asked: &service::Nap) -> Result<service::Napped, Unanswered> {
        use service::Napped;
        let mut all = service::Naps::none();
        for turn in 0..asked.turns {
            let first = asked.first.wrapping_add(turn.wrapping_mul(asked.frames));
            let offered = self.offers_at_once(asked.to, first, asked.frames);
            step!(offered.await?, Napped::Refused);
            let ask = Ask::Nap {
                away: asked.away,
                beats: asked.beats,
                lead_micros: asked.lead_micros,
                behind: asked.frames,
            };
            match self.radio(ask).await? {
                Reply::Napped(settled, turn) => {
                    if settled.acknowledged == 0 {
                        all.unheard = all.unheard.saturating_add(1);
                    }
                    all.settled = sum(&all.settled, settled);
                    counted(&mut all, turn);
                }
                Reply::Refused(refusal) => return Ok(Napped::Refused(*refusal)),
                _ => {
                    let _done = self.network(Order::Withdraw).await?;
                    return Ok(Napped::Hung(all));
                }
            }
        }
        Ok(Napped::Napped(all))
    }

    async fn relay(&mut self, asked: &service::Relay) -> Result<Relays, Unanswered> {
        let over = asked.over;
        let between = match self.radio(Ask::Relays(over)).await? {
            Reply::Relays(between) => *between,
            other => return Ok(Relays::Refused(other.refusal())),
        };
        let _done = self.network(Order::Relay { over, between }).await?;
        Ok(Relays::Relays)
    }

    /// Wait until what came was forwarded and settled.
    async fn end_relay(&mut self) -> Result<Relayed, Unanswered> {
        let (over, of) = match self.network(Order::EndRelay).await? {
            Said::Relayed { over, of } => (over, of),
            Said::Hung => return Ok(Relayed::Hung),
            Said::Done | Said::Took(_) | Said::NoRelay => {
                return Ok(Relayed::Refused(Refusal::NotLinked));
            }
        };
        Ok(match self.radio(Ask::RelayWent(over)).await? {
            Reply::RelayWent(settled) => Relayed::Ended {
                of,
                settled: *settled,
            },
            Reply::Hung => Relayed::Hung,
            other => Relayed::Refused(other.refusal()),
        })
    }

    /// What was received since this was asked last.
    async fn take(&mut self) -> Result<Taken, Unanswered> {
        // The network first: what the engine refused behind it is the next answer's.
        let Said::Took(Came {
            from,
            group,
            lent,
            copied,
        }) = self.network(Order::Take).await?
        else {
            return Ok(Taken::Refused(Refusal::StepFailed));
        };
        Ok(match self.radio(Ask::Took).await? {
            Reply::Took(took) => Taken::Taken(Received {
                from,
                group,
                lent,
                copied,
                ..*took
            }),
            other => Taken::Refused(other.refusal()),
        })
    }

    /// The answer of what the data's level does alone, and the network is told of a link.
    async fn whole(&mut self, command: &Command, ask: Ask) -> Result<Answer, Unanswered> {
        let answer = match self.radio(ask).await? {
            Reply::Host(answer) => answer.clone(),
            other => refused(command, other.refusal()),
        };
        let told = match (command, &answer) {
            (Command::Join(join), Answer::Joined(Joined::Joined)) => Order::Peer {
                at: join.at,
                is: Some(join.peer),
            },
            (Command::Stop(_), Answer::Stopped(Stopped::Stopped { .. })) => Order::Rest,
            _ => return Ok(answer),
        };
        let _done = self.network(told).await?;
        Ok(answer)
    }

    async fn answers(&mut self, command: &Command) -> Result<Answer, Unanswered> {
        // What the data's level answers alone is asked at one place below: a future for each would lie in this one's frame.
        let ask = match command {
            Command::BringUp(_) => Ask::BringUp,
            Command::Stop(_) => Ask::Stop,
            Command::Reinstall(_) => Ask::Reinstall,
            Command::Disturb(asked) => Ask::Disturb(asked.by),
            Command::WatchMemory(asked) => Ask::WatchMemory(asked.look),
            Command::Join(join) => Ask::Join(*join),
            Command::Renew(renew) => Ask::Renew(*renew),
            Command::Agree(asked) => Ask::Agree(asked.at, asked.category),
            Command::StartBss(asked) => Ask::StartBss(*asked),
            Command::HearGroup(asked) => Ask::HearGroup(asked.key),
            Command::Probe(asked) => Ask::Own(Own::Probes, asked.frames),
            Command::Forge(asked) => Ask::Own(Own::Forged(*asked), asked.frames),
            Command::Listen(asked) => Ask::Listen(*asked),
            Command::SetPowerMode(asked) => Ask::SetPowerMode(asked.mode),
            Command::Move(asked) => Ask::Move(*asked),
            Command::SetRate(asked) => Ask::SetRate(asked.rate),
            Command::WatchChannel(asked) => Ask::WatchChannel(asked.micros),
            Command::AskLines(_) => Ask::Lines,
            Command::Send(asked) => return Ok(Answer::Sent(self.send(asked).await?)),
            Command::SendWithoutAnEnd(asked) => {
                return Ok(Answer::Sent(self.send_without_an_end(*asked).await?));
            }
            Command::SendGroup(asked) => {
                return Ok(Answer::GroupSent(self.send_group(asked).await?));
            }
            Command::Leave(asked) => return Ok(Answer::Left(self.leave(asked).await?)),
            Command::EndInterface(asked) => {
                return Ok(Answer::InterfaceEnded(self.end_interface(asked).await?));
            }
            Command::MoveUnder(asked) => {
                return Ok(Answer::MovedUnder(self.move_under(asked).await?));
            }
            Command::Nap(asked) => return Ok(Answer::Napped(self.nap(asked).await?)),
            Command::Relay(asked) => return Ok(Answer::Relays(self.relay(asked).await?)),
            Command::EndRelay(_) => return Ok(Answer::Relayed(self.end_relay().await?)),
            Command::Take(_) => return Ok(Answer::Taken(self.take().await?)),
            Command::End(asked) => {
                // The counts of a radio that is up.
                if let Taken::Refused(refusal) = self.take().await? {
                    return Ok(refused(command, refusal));
                }
                let _came = self.network(Order::Receives(asked.behind)).await?;
                return Ok(Answer::Ending(Ending::Ends));
            }
        };
        self.whole(command, ask).await
    }
}

impl Run<Owner> for Command {
    type Answer<'c>
        = &'c Answer
    where
        Owner: 'c;
    async fn run(self, owner: &mut Owner) -> Ran<&Answer> {
        *owner.answer = owner.answers(&self).await?;
        if let (Self::End(asked), Answer::Ending(Ending::Ends)) = (&self, &*owner.answer) {
            owner.ends.ready().await.send(asked.way);
        }
        Ok(owner.answer)
    }
}

/// Two counts as one.
/// `all` with one more `turn`.
fn counted(all: &mut service::Naps, turn: &Turn) {
    all.turns = all.turns.saturating_add(1);
    all.passes = all.passes.saturating_add(turn.passes);
    all.shuts = all.shuts.and(turn.shut);
    all.back = all.back.and(turn.back);
    match turn.behind {
        Some(behind) => {
            all.heard = all.heard.saturating_add(1);
            all.behind = all.behind.and(behind);
        }
        None => {
            all.missed = all.missed.saturating_add(1);
            if turn.passes > 0 {
                all.missed_at_a_pass = all.missed_at_a_pass.saturating_add(1);
            }
        }
    }
    if let Some(away) = turn.away {
        all.closes = all.closes.and(away.closes);
        all.rested = all.rested.and(away.rested);
        all.late = all.late.and(away.late);
        all.wakes = all.wakes.and(away.wakes);
        all.raised = all.raised.saturating_add(away.raised);
        all.raised_bits |= away.raised_bits;
    }
}

const fn sum(one: &Settled, other: &Settled) -> Settled {
    Settled {
        by_interrupt: one.by_interrupt.saturating_add(other.by_interrupt),
        otherwise: one.otherwise.saturating_add(other.otherwise),
        acknowledged: one.acknowledged.saturating_add(other.acknowledged),
        unanswered: one.unanswered.saturating_add(other.unanswered),
        collided: one.collided.saturating_add(other.collided),
        withdrawn: one.withdrawn.saturating_add(other.withdrawn),
        lost: one.lost.saturating_add(other.lost),
        aggregates: one.aggregates.saturating_add(other.aggregates),
        longest: if one.longest > other.longest {
            one.longest
        } else {
            other.longest
        },
        next: Next {
            ready: one.next.ready.saturating_add(other.next.ready),
            went: one.next.went.saturating_add(other.next.went),
            missed: one.next.missed.saturating_add(other.next.missed),
            unanswered: one.next.unanswered.saturating_add(other.next.unanswered),
            held: one.next.held.saturating_add(other.next.held),
        },
    }
}

/// `command`'s answer that nothing was done for `refusal`.
const fn refused(command: &Command, refusal: Refusal) -> Answer {
    match command {
        Command::BringUp(_) => Answer::BroughtUp(BroughtUp::Refused(refusal)),
        Command::Join(_) => Answer::Joined(Joined::Refused(refusal)),
        Command::Listen(_) => Answer::Listening(Listening::Refused(refusal)),
        Command::SetPowerMode(_) => Answer::PowerModeSet(PowerModeSet::Refused(refusal)),
        Command::Agree(_) => Answer::Agreed(Agreed::Refused(refusal)),
        Command::Renew(_) => Answer::Renewed(Renewed::Refused(refusal)),
        Command::StartBss(_) => Answer::BssStarted(BssStarted::Refused(refusal)),
        Command::HearGroup(_) => Answer::GroupHeard(GroupHeard::Refused(refusal)),
        Command::SendGroup(_) => Answer::GroupSent(GroupSent::Refused(refusal)),
        Command::Probe(_) => Answer::Probed(Probed::Refused(refusal)),
        Command::Forge(_) => Answer::Forged(Forged::Refused(refusal)),
        Command::Leave(_) => Answer::Left(Left::Refused(refusal)),
        Command::EndInterface(_) => Answer::InterfaceEnded(InterfaceEnded::Refused(refusal)),
        Command::Send(_) | Command::SendWithoutAnEnd(_) => Answer::Sent(Sent::Refused(refusal)),
        Command::SetRate(_) => Answer::RateSet(RateSet::Refused(refusal)),
        Command::WatchChannel(_) => Answer::ChannelWatched(ChannelWatched::Refused(refusal)),
        Command::Relay(_) => Answer::Relays(Relays::Refused(refusal)),
        Command::EndRelay(_) => Answer::Relayed(Relayed::Refused(refusal)),
        Command::Take(_) => Answer::Taken(Taken::Refused(refusal)),
        Command::AskLines(_) => Answer::Lines(LinesTaken::Refused(refusal)),
        Command::Stop(_) => Answer::Stopped(Stopped::Refused(refusal)),
        Command::Move(_) => Answer::Moved(Moved::Refused(refusal)),
        Command::MoveUnder(_) => Answer::MovedUnder(MovedUnder::Refused(refusal)),
        Command::Nap(_) => Answer::Napped(service::Napped::Refused(refusal)),
        Command::Disturb(_) => Answer::Disturbed(Disturbed::Refused(refusal)),
        Command::WatchMemory(_) => Answer::MemoryWatched(MemoryWatched::Refused(refusal)),
        Command::Reinstall(_) => Answer::Reinstalled(Reinstalled::Refused(refusal)),
        Command::End(_) => Answer::Ending(Ending::Refused(refusal)),
    }
}
