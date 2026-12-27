use super::*;
use crate::seq;
use oer_protocols_ieee80211_wire::block_ack::frame::parse_block_ack_action;
use oer_protocols_ieee80211_wire::qos::Tid;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP5: WmmUserPriority = WmmUserPriority::UP5;
const UP7: WmmUserPriority = WmmUserPriority::UP7;

const VALUES: TxBlockAckPolicyValues = TxBlockAckPolicyValues {
    window: BlockAckWindow::constant::<32>(),
    negotiation_timeout: Duration::from_millis(100),
    retry: TxBlockAckRetry {
        attempts: NonZeroU8::new(2).unwrap(),
        interval: Duration::from_millis(10),
    },
    idle: Idleness::After(TimeUnits::new(5_000)),
    member_attempts: NonZeroU8::new(4).unwrap(),
};

const fn policy(values: TxBlockAckPolicyValues) -> TxBlockAckPolicy {
    match TxBlockAckPolicy::new(values) {
        Ok(policy) => policy,
        Err(_) => panic!("the values are a policy"),
    }
}

static POLICY: TxBlockAckPolicy = policy(VALUES);
static NEVER: TxBlockAckPolicy = policy(TxBlockAckPolicyValues {
    idle: Idleness::Never,
    ..VALUES
});

fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1_000)
}

fn of(tids: &[WmmUserPriority]) -> Priorities {
    tids.iter()
        .copied()
        .fold(Priorities::EMPTY, Priorities::with)
}

/// An association that admits agreements, by `policy`.
fn admitted(policy: &'static TxBlockAckPolicy) -> Negotiator {
    let mut tx = Negotiator::new(policy);
    tx.associate(BlockAckAdmission::Admitted);
    tx
}

/// The one answer that a request of `tid` can use, but for what `change` makes of it.
struct Answer {
    token: DialogToken,
    status: StatusCode,
    policy: BlockAckPolicy,
    tid: Tid,
    window: BufferSize,
    timeout: BlockAckTimeout,
}

impl Answer {
    fn to(ask: AgreementAsk) -> Self {
        Self {
            token: ask.dialog_token,
            status: StatusCode::SUCCESS,
            policy: BlockAckPolicy::Immediate,
            tid: ask.tid.tid(),
            window: BufferSize::Window(ask.window),
            timeout: BlockAckTimeout::NEVER,
        }
    }

    fn action(self) -> BlockAckAction {
        BlockAckAction::AddbaResponse {
            dialog_token: self.token,
            status: self.status,
            timeout: self.timeout,
            parameters: AddbaParameters::new(
                self.policy,
                AmsduSupport::Supported,
                self.tid,
                self.window,
            ),
        }
    }
}

fn delba(tid: WmmUserPriority, initiator: DelbaInitiator) -> BlockAckAction {
    BlockAckAction::Delba {
        tid: tid.tid(),
        initiator,
        reason: ReasonCode::UNSPECIFIED,
    }
}

/// What the engine hears, all of it.
fn told(tx: &mut Negotiator) -> std::vec::Vec<(WmmUserPriority, Agreed)> {
    std::iter::from_fn(|| {
        let word = tx.tells()?;
        tx.told(word.0);
        Some(word)
    })
    .collect()
}

/// `tid` is asked for at `now`, and the request was delivered.
fn asked(tx: &mut Negotiator, tid: WmmUserPriority, now: Instant) -> AgreementAsk {
    tx.wants(of(&[tid]), now);
    let ask = tx.asks(now).expect("it is due at once");
    assert_eq!(ask.tid, tid);
    tx.asked(RequestEnd::Delivered, now);
    ask
}

/// `tid` has an agreement for which the peer named `timeout`.
fn agreed(tx: &mut Negotiator, tid: WmmUserPriority, timeout: BlockAckTimeout) {
    let ask = asked(tx, tid, at(0));
    tx.heard(
        Answer {
            timeout,
            ..Answer::to(ask)
        }
        .action(),
    );
    assert!(matches!(told(tx)[..], [(whose, Agreed::Window(..))] if whose == tid));
}

#[test]
fn a_policy_names_a_window_and_times_that_can_be() {
    let refused = |values| TxBlockAckPolicy::new(values).err();
    let window = BlockAckWindow::constant::<65>();
    for (values, why) in [
        (
            TxBlockAckPolicyValues { window, ..VALUES },
            TxBlockAckPolicyError::InvalidWindow(window),
        ),
        (
            TxBlockAckPolicyValues {
                negotiation_timeout: Duration::ZERO,
                ..VALUES
            },
            TxBlockAckPolicyError::ZeroTimeout,
        ),
        (
            TxBlockAckPolicyValues {
                idle: Idleness::After(TimeUnits::new(0)),
                ..VALUES
            },
            TxBlockAckPolicyError::ZeroIdleness,
        ),
    ] {
        assert_eq!(refused(values), Some(why));
    }
}

#[test]
fn a_request_has_its_token_its_tid_and_the_policys_window() {
    let mut tx = admitted(&POLICY);
    let ask = asked(&mut tx, UP7, at(0));
    assert_eq!(
        ask.body(seq(0x0abc)),
        [3, 0, 1, 0x1e, 0x08, 0, 0, 0xc0, 0xab]
    );
}

/// Without an association, or with one that admits none, nothing is watched and nothing is asked.
#[test]
fn an_association_that_admits_no_agreement_asks_for_none() {
    let mut refused = Negotiator::new(&POLICY);
    refused.associate(BlockAckAdmission::Refused);
    for mut tx in [Negotiator::new(&POLICY), refused] {
        assert_eq!(tx.watch(), None);
        tx.wants(of(&[UP0]), at(0));
        assert_eq!((tx.asks(at(0)), tx.owes_at()), (None, None));
    }
}

/// One TID is negotiated at a time, and nothing is watched meanwhile. The next one says again that it
/// wants an agreement.
#[test]
fn one_tid_is_negotiated_at_a_time() {
    let mut tx = admitted(&POLICY);
    assert_eq!(tx.watch(), Some(of(&WmmUserPriority::ALL)));
    let ask = asked(&mut tx, UP5, at(0));
    assert_eq!(tx.watch(), None);
    tx.wants(of(&[UP0]), at(1));
    assert_eq!(tx.asks(at(1)), None);
    tx.heard(Answer::to(ask).action());
    assert_eq!(tx.watch(), None, "the engine has not heard of it");
    let idle = Idleness::After(TimeUnits::new(5_000));
    assert_eq!(told(&mut tx), [(UP5, Agreed::Window(VALUES.window, idle))]);
    assert_eq!(tx.watch(), Some(of(&WmmUserPriority::ALL)));
    let next = asked(&mut tx, UP0, at(2));
    assert_ne!(next.dialog_token, ask.dialog_token);
}

#[test]
fn the_tokens_go_round_without_zero() {
    let mut tx = admitted(&POLICY);
    let mut before = None;
    for _ in 0..600 {
        tx.associate(BlockAckAdmission::Admitted);
        let token = asked(&mut tx, UP0, at(0)).dialog_token;
        assert_ne!(token, DialogToken::new(0));
        assert_ne!(before, Some(token));
        before = Some(token);
    }
}

/// Each request that nobody answered costs an attempt, and the last closes the TID until the next
/// association. The engine hears of the end of each, since the TID rested for it.
#[test]
fn attempts_without_an_answer_close_the_tid() {
    let mut tx = admitted(&POLICY);
    asked(&mut tx, UP0, at(0));
    assert_eq!(tx.deadline(), Some(at(100)));
    tx.tick(at(99));
    assert_eq!(tx.tells(), None);
    tx.tick(at(100));
    assert_eq!(tx.owes_at(), None, "the engine has not heard of the end");
    assert_eq!(tx.asks(at(110)), None);
    assert_eq!(told(&mut tx), [(UP0, Agreed::Nothing)]);
    assert_eq!(tx.owes_at(), Some(at(110)));
    assert_eq!(tx.asks(at(109)), None);
    assert!(tx.asks(at(110)).is_some());
    tx.asked(RequestEnd::Unanswered, at(111));
    assert_eq!(told(&mut tx), [(UP0, Agreed::Nothing)]);
    assert_eq!((tx.owes_at(), tx.deadline()), (None, None));
    let others = of(&WmmUserPriority::ALL).without(UP0);
    assert_eq!(tx.watch(), Some(others));
    tx.wants(of(&[UP0]), at(200));
    assert_eq!(tx.asks(at(200)), None);
    tx.associate(BlockAckAdmission::Admitted);
    asked(&mut tx, UP0, at(300));
}

/// One that did not go asked nobody: its TID is open as before, however often, and the engine says again
/// that it wants one, as soon as the peer can be asked.
#[test]
fn a_request_that_did_not_go_costs_no_attempt() {
    let mut tx = admitted(&POLICY);
    for turn in 0..5 {
        tx.wants(of(&[UP0]), at(turn));
        assert!(tx.asks(at(turn)).is_some(), "{turn}");
        tx.asked(RequestEnd::NotSent, at(turn));
        assert_eq!(told(&mut tx), [(UP0, Agreed::Nothing)]);
        assert_eq!((tx.owes_at(), tx.deadline()), (None, None));
        assert_eq!(tx.watch(), Some(of(&WmmUserPriority::ALL)));
    }
}

/// The answer may be read before the end of the request, which then says nothing any more.
#[test]
fn an_answer_may_come_before_the_end_of_its_request() {
    for end in [
        RequestEnd::Delivered,
        RequestEnd::Unanswered,
        RequestEnd::NotSent,
    ] {
        let mut tx = admitted(&POLICY);
        tx.wants(of(&[UP0]), at(0));
        let ask = tx.asks(at(0)).unwrap();
        tx.heard(Answer::to(ask).action());
        tx.asked(end, at(1));
        assert!(matches!(told(&mut tx)[..], [(UP0, Agreed::Window(..))]));
        assert_eq!((tx.deadline(), tx.owes_at()), (None, None));
    }
}

/// The window is the smaller of the two (IEEE Std 802.11-2024, 10.25.2).
#[test]
fn a_larger_window_is_an_acceptance_of_ours() {
    for (granted, ours) in [(64, 32), (2, 2)] {
        let mut tx = admitted(&NEVER);
        let ask = asked(&mut tx, UP0, at(0));
        let window = BufferSize::Window(BlockAckWindow::new(granted).unwrap());
        tx.heard(
            Answer {
                window,
                ..Answer::to(ask)
            }
            .action(),
        );
        let window = BlockAckWindow::new(ours).unwrap();
        assert_eq!(
            told(&mut tx),
            [(UP0, Agreed::Window(window, Idleness::Never))]
        );
    }
}

/// A refusal closes the TID, and the peer is owed nothing.
#[test]
fn a_refusal_closes_the_tid() {
    let mut tx = admitted(&POLICY);
    let ask = asked(&mut tx, UP0, at(0));
    let status = StatusCode::REQUEST_DECLINED;
    tx.heard(
        Answer {
            status,
            ..Answer::to(ask)
        }
        .action(),
    );
    assert_eq!(told(&mut tx), [(UP0, Agreed::Nothing)]);
    assert_eq!(tx.delba(), None);
    assert!(!tx.watch().unwrap().has(UP0));
}

/// A grant that cannot be used ends by a DELBA, since the peer may keep it, and closes the TID.
#[test]
fn a_grant_that_cannot_be_used_is_ended() {
    type Change = fn(Answer) -> Answer;
    let changes: [Change; 3] = [
        |answer| Answer {
            policy: BlockAckPolicy::Delayed,
            ..answer
        },
        |answer| Answer {
            tid: UP7.tid(),
            ..answer
        },
        |answer| Answer {
            window: BufferSize::Unnamed,
            ..answer
        },
    ];
    for change in changes {
        let mut tx = admitted(&POLICY);
        let ask = asked(&mut tx, UP0, at(0));
        tx.heard(change(Answer::to(ask)).action());
        assert_eq!(told(&mut tx), [(UP0, Agreed::Nothing)]);
        let owed = tx.delba().unwrap();
        assert_eq!((owed.tid, owed.reason), (UP0, ReasonCode::END_BLOCK_ACK));
        assert_eq!((tx.watch(), tx.owes_at()), (None, Some(Instant::EPOCH)));
        tx.delba_went(UP0);
        assert_eq!(tx.delba(), None);
        assert!(!tx.watch().unwrap().has(UP0));
    }
}

/// An answer to another request, and one that nobody waits for, change nothing.
#[test]
fn an_answer_without_its_request_changes_nothing() {
    let mut tx = admitted(&POLICY);
    let ask = asked(&mut tx, UP0, at(0));
    let token = ask.dialog_token.next_nonzero();
    tx.heard(
        Answer {
            token,
            ..Answer::to(ask)
        }
        .action(),
    );
    assert_eq!((tx.tells(), tx.deadline()), (None, Some(at(100))));
    tx.tick(at(100));
    told(&mut tx);
    tx.heard(Answer::to(ask).action());
    assert_eq!(tx.tells(), None, "it came too late");
}

/// An idle agreement ends at the shorter of the two times, and its DELBA says whose that was: the
/// timeout that both agreed on, or our own wish.
#[test]
fn an_idle_agreement_ends_for_the_reason_of_its_time() {
    let after = |units| Idleness::After(TimeUnits::new(units));
    for (policy, units, idle, reason) in [
        (&POLICY, 0, after(5_000), ReasonCode::END_BLOCK_ACK),
        (&POLICY, 1_000, after(1_000), ReasonCode::TIMEOUT),
        (&POLICY, 5_000, after(5_000), ReasonCode::TIMEOUT),
        (&POLICY, u16::MAX, after(5_000), ReasonCode::END_BLOCK_ACK),
        (&NEVER, u16::MAX, after(u16::MAX), ReasonCode::TIMEOUT),
        (&NEVER, 0, Idleness::Never, ReasonCode::END_BLOCK_ACK),
    ] {
        let mut tx = admitted(policy);
        let ask = asked(&mut tx, UP5, at(0));
        let timeout = BlockAckTimeout::of(TimeUnits::new(units));
        tx.heard(
            Answer {
                timeout,
                ..Answer::to(ask)
            }
            .action(),
        );
        assert_eq!(
            told(&mut tx),
            [(UP5, Agreed::Window(VALUES.window, idle))],
            "{units}"
        );
        tx.idle(of(&[UP0, UP5]));
        assert_eq!(told(&mut tx), [(UP5, Agreed::Nothing)]);
        let owed = tx.delba().unwrap();
        assert_eq!(
            parse_block_ack_action(&owed.body()),
            Some(BlockAckAction::Delba {
                tid: UP5.tid(),
                initiator: DelbaInitiator::Originator,
                reason,
            })
        );
        // Its next data asks for another.
        tx.delba_went(UP5);
        assert!(tx.watch().unwrap().has(UP5));
        asked(&mut tx, UP5, at(9_000));
    }
}

/// The recipient's DELBA ends our agreement, and the next data asks for another. One of the peer's own
/// agreement is none of ours, and one of the TID that is negotiated is of an agreement before.
#[test]
fn the_recipients_delba_ends_the_agreement_that_stands() {
    let mut tx = admitted(&POLICY);
    agreed(&mut tx, UP0, BlockAckTimeout::NEVER);
    tx.heard(delba(UP0, DelbaInitiator::Originator));
    tx.heard(delba(UP5, DelbaInitiator::Recipient));
    assert_eq!(tx.tells(), None);
    tx.heard(delba(UP0, DelbaInitiator::Recipient));
    assert_eq!(told(&mut tx), [(UP0, Agreed::Nothing)]);
    assert_eq!(tx.delba(), None, "it wants no answer");
    assert_eq!(tx.watch(), Some(of(&WmmUserPriority::ALL)));
    let ask = asked(&mut tx, UP0, at(5));
    tx.heard(delba(UP0, DelbaInitiator::Recipient));
    assert_eq!(tx.tells(), None);
    tx.heard(Answer::to(ask).action());
    assert!(matches!(told(&mut tx)[..], [(UP0, Agreed::Window(..))]));
}

/// An agreement that the engine has none of serves nothing: it ends, and another is asked for.
#[test]
fn an_agreement_that_the_engine_lacks_ends() {
    let mut tx = admitted(&POLICY);
    agreed(&mut tx, UP0, BlockAckTimeout::NEVER);
    tx.wants(of(&[UP0]), at(1));
    assert_eq!(told(&mut tx), [(UP0, Agreed::Nothing)]);
    assert_eq!(tx.delba().map(|owed| owed.tid), Some(UP0));
    tx.delba_went(UP0);
    asked(&mut tx, UP0, at(2));
}

/// Nothing of an association outlives it: neither what it owed nor its request, whose answer is late.
#[test]
fn an_association_begins_with_nothing_of_the_last() {
    let mut tx = admitted(&POLICY);
    agreed(&mut tx, UP0, BlockAckTimeout::NEVER);
    tx.idle(of(&[UP0]));
    let owed = tx.delba();
    assert!(owed.is_some() && tx.tells().is_some());
    tx.associate(BlockAckAdmission::Admitted);
    assert_eq!((tx.delba(), tx.tells()), (None, None));
    let ask = asked(&mut tx, UP5, at(0));
    tx.associate(BlockAckAdmission::Admitted);
    assert_eq!(tx.deadline(), None);
    tx.heard(Answer::to(ask).action());
    assert_eq!(tx.tells(), None);
}

fn answers(count: usize) {
    let accepted = [3, 1, 1, 0, 0, 0x1f, 0x08, 0, 0];
    let mut extended = std::vec::Vec::from(accepted);
    // An HE peer's ADDBA Extension element behind the fixed fields.
    extended.extend_from_slice(&[159, 1, 0]);
    for grant in [&accepted[..], &extended] {
        let mut tx = admitted(&POLICY);
        asked(&mut tx, UP7, at(0));
        tx.heard(parse_block_ack_action(grant).unwrap());
        assert!(matches!(told(&mut tx)[..], [(UP7, Agreed::Window(..))]));
    }
    let rejected = [3, 1, 1, 37, 0, 0, 0, 0, 0];
    oer_protocols_ieee80211_wire::fuzz::inputs(
        &[&accepted, &extended, &rejected],
        count,
        32,
        |bytes| {
            let Some(action) = parse_block_ack_action(bytes) else {
                return;
            };
            let mut tx = admitted(&POLICY);
            asked(&mut tx, UP7, at(0));
            tx.heard(action);
            if let Some((tid, Agreed::Window(window, _))) = tx.tells() {
                assert!(tid == UP7 && window <= VALUES.window);
            }
        },
    );
}

#[test]
fn an_answer_never_panics() {
    answers(oer_protocols_ieee80211_wire::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn an_answer_never_panics_full() {
    answers(oer_protocols_ieee80211_wire::fuzz::FULL);
}
