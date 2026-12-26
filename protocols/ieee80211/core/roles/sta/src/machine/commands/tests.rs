use super::*;
use oer_protocols_radio_contracts_installation::LocalId;

type Path = Root<LocalId<'static>>;

/// Only a request that was admitted ends, once, and its end is not written over.
#[test]
fn only_an_awaited_request_ends_and_once() {
    let (mut commands, credits) = Commands::<Path>::new();
    let scan_over = StaCommandOutcome::BackgroundScan { interrupted: None };
    assert!(commands.awaited(StaCommand::BackgroundScan).is_none());
    commands.scan_ends(None);
    commands.over(StaDisconnectReason::Requested);
    assert!(commands.poll().is_none(), "nobody asked");

    commands.reserve(StaRequest::new(7, credits.scan));
    commands.scan_ends(None);
    assert!(commands.awaited(StaCommand::BackgroundScan).is_none());
    commands.over(StaDisconnectReason::Requested);
    let ended = commands.poll().expect("it ended");
    assert_eq!((ended.request.correlation(), ended.outcome), (7, scan_over));
    assert!(commands.poll().is_none(), "once");
}
