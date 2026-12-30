//! What the host asks of one interface, written once for the two: each of their modules names its
//! part of the engine, its peers, its rule and its link, and expands [`commands!`] over them.

macro_rules! commands {
    () => {
        use oer_hil_services_wifi_port::{Join, Protection, Refusal, Renew};
        use oer_portable_values_bounded::Index;
        use oer_protocols_ieee80211_contracts_lower_mac::InterfaceProtection;
        use oer_protocols_ieee80211_core_datapath::engine::{
            KeyPlace, NamePlace, Peer, PeerPlace, ReceiveRule, Rest,
        };
        use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
        use oer_protocols_ieee80211_wire::security::Spp;
        use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

        use super::{On, PEERS, individual, keys_home, new_key};

        fn flowing<'a, 'r, 'e, 'p, 'id>(
            engine: &'a mut Engine<'r, 'e, 'p, 'id>,
        ) -> Option<Flowing<'a, 'r, 'e, 'p, 'id>> {
            engine.interface::<Part<'r, 'e, 'p, 'id>>()
        }

        /// The peer of number `at` of the interface's.
        fn named(at: u8) -> Result<Name, Refusal> {
            Index::<COUNT>::try_from_byte(at)
                .map(Name::of_index)
                .ok_or(Refusal::Peer)
        }

        /// The radio's name of the interface's peer `at`.
        pub(crate) fn numbered(at: u8) -> Result<Peer<PEERS>, Refusal> {
            Ok(named(at)?.peer())
        }

        /// Link a peer of the interface whose address is `own`, its key written when it has one.
        pub(crate) fn join(
            mut on: On<'_, '_, '_, '_, '_>,
            join: &Join,
            own: IndividualAddress,
        ) -> Result<Rest, Refusal> {
            keys_home(&mut on);
            let other = individual(join.peer).ok_or(Refusal::Address)?;
            let name = named(join.at)?;
            let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
            if let ReceiveRule::Off(off) = data.rule() {
                let rule = rule(other).ok_or(Refusal::StepFailed)?;
                let protection = match join.protection {
                    Protection::Open => InterfaceProtection::Open,
                    Protection::Sealed(_) => InterfaceProtection::Ccmp128(Spp::NotNegotiated),
                };
                off.set(&rule, protection, on.port);
            }
            let PeerPlace::Free(free) = peer(&mut data, name) else {
                return Err(Refusal::Linked);
            };
            let mut turn = on.ends.turn(on.port, on.now);
            let qos = super::qos(join.traffic);
            let owed = link(free, (own, other), qos, &mut turn).ok_or(Refusal::Address)?;
            let Protection::Sealed(octets) = join.protection else {
                return Ok(owed);
            };
            let PeerPlace::Linked(mut linked) = peer(&mut data, name) else {
                return Err(Refusal::NotLinked);
            };
            let KeyPlace::Empty(empty) = linked.key() else {
                return Err(Refusal::KeyWaits);
            };
            let room = turn.told.key.take()?;
            // The last place was asked for above.
            let (written, _) = empty.install(new_key(room, other, octets), &mut turn);
            Ok(owed.and(written))
        }

        /// Put another key in the place of a peer's.
        pub(crate) fn renew(mut on: On<'_, '_, '_, '_, '_>, renew: Renew) -> Result<Rest, Refusal> {
            keys_home(&mut on);
            let name = named(renew.at)?;
            let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
            let address = on
                .ends
                .net
                .address(name.peer())
                .and_then(individual)
                .ok_or(Refusal::NotLinked)?;
            let PeerPlace::Linked(mut linked) = peer(&mut data, name) else {
                return Err(Refusal::NotLinked);
            };
            let installed = match linked.key() {
                KeyPlace::Installed(installed) => installed,
                KeyPlace::Empty(_) => return Err(Refusal::NoKey),
                KeyPlace::Writing(_) => return Err(Refusal::KeyWaits),
            };
            let room = on.ends.told.key.take()?;
            // The last place was asked for above.
            let mut turn = on.ends.turn(on.port, on.now);
            let (written, _) = installed.renew(new_key(room, address, renew.key), &mut turn);
            Ok(written)
        }

        /// Name the TID of the frames to peer `at`, for the number of the next: they wait until the
        /// name's hold ends.
        pub(crate) fn names(on: On<'_, '_, '_, '_, '_>, at: u8) -> Result<Rest, Refusal> {
            let name = named(at)?;
            let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
            let PeerPlace::Linked(mut linked) = peer(&mut data, name) else {
                return Err(Refusal::NotLinked);
            };
            let NamePlace::Unnamed(unnamed) = linked.naming() else {
                return Err(Refusal::StepFailed);
            };
            let mut turn = on.ends.turn(on.port, on.now);
            unnamed
                .name(crate::ends::PRIORITY, &mut turn)
                .map_err(|_| Refusal::StepFailed)
        }

        /// The number of the next frame to peer `at`, once none of the last ones is out.
        pub(crate) fn next(
            on: On<'_, '_, '_, '_, '_>,
            at: u8,
        ) -> Result<Option<SequenceNumber>, Refusal> {
            let name = named(at)?;
            let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
            let PeerPlace::Linked(mut linked) = peer(&mut data, name) else {
                return Err(Refusal::NotLinked);
            };
            Ok(match linked.naming() {
                NamePlace::Named(named) => Some(named.number()),
                NamePlace::Unnamed(_) | NamePlace::Draining(_) => None,
            })
        }

        /// The name's hold ends: with an agreement of `window`, or without one.
        pub(crate) fn unnames(
            on: On<'_, '_, '_, '_, '_>,
            at: u8,
            window: Option<BlockAckWindow>,
        ) -> Result<Rest, Refusal> {
            let name = named(at)?;
            let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
            let PeerPlace::Linked(mut linked) = peer(&mut data, name) else {
                return Err(Refusal::NotLinked);
            };
            let NamePlace::Named(named) = linked.naming() else {
                return Err(Refusal::StepFailed);
            };
            let mut turn = on.ends.turn(on.port, on.now);
            Ok(match window {
                Some(window) => named.tx_agreement(window, &mut turn),
                None => named.release(&mut turn),
            })
        }

        /// End the link of peer `at`, and with the interface's last one its receive rule.
        pub(crate) fn unlink(on: On<'_, '_, '_, '_, '_>, at: u8) -> Result<Rest, Refusal> {
            let name = named(at)?;
            let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
            let PeerPlace::Linked(linked) = peer(&mut data, name) else {
                return Err(Refusal::NotLinked);
            };
            let owed = linked.unlink(&mut on.ends.turn(on.port, on.now));
            let last = Index::<COUNT>::every()
                .map(Name::of_index)
                .all(|each| matches!(peer(&mut data, each), PeerPlace::Free(_)));
            if last && let ReceiveRule::Set(set) = data.rule() {
                set.end(on.port);
            }
            Ok(owed)
        }
    };
}
pub(super) use commands;

/// What is the radio's and asked through the data of one interface, that of the module it is
/// expanded in.
macro_rules! radio {
    () => {
        use oer_protocols_ieee80211_contracts_lower_mac::{GateNow, Running};
        use oer_protocols_ieee80211_core_datapath::engine::RxRefusals;

        /// The radio runs: the gate opens.
        pub(crate) fn opens<'id>(
            on: On<'_, '_, '_, '_, 'id>,
            running: &Running<'id>,
        ) -> Option<Rest> {
            let mut data = flowing(on.engine)?;
            let ((), owed) = data.gate(&mut on.ends.turn(on.port, on.now), |gate, port| {
                if let GateNow::Shut(shut) = gate {
                    let _open = shut.open(port, running);
                }
            });
            Some(owed)
        }

        pub(crate) fn in_parts(
            engine: &mut Engine<'_, '_, '_, '_>,
        ) -> Option<oer_protocols_ieee80211_core_datapath::engine::UnitsInParts> {
            Some(flowing(engine)?.units_in_parts())
        }

        /// The radio's refusals of received frames.
        pub(crate) fn refusals(engine: &mut Engine<'_, '_, '_, '_>) -> Option<RxRefusals> {
            Some(flowing(engine)?.refusals())
        }
    };
}
pub(super) use radio;
