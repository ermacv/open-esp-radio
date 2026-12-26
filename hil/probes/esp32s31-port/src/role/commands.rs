//! What the host asks of one interface, written once for the two: each of their modules names its
//! part of the engine, its peers, its rule and its link, and expands [`commands!`] over them.

macro_rules! commands {
    () => {
        use oer_hil_services_wifi_port::{Join, Protection, Refusal, Renew};
        use oer_portable_values_bounded::Index;
        use oer_protocols_ieee80211_contracts_lower_mac::{InterfaceProtection, Stopped};
        use oer_protocols_ieee80211_core_datapath::engine::{
            DataPlace, KeyPlace, Peer, PeerPlace, ReceiveRule, Rest,
        };
        use oer_protocols_ieee80211_wire::security::Spp;

        use super::{On, PEERS, individual, new_key, protection};

        fn flowing<'a, 'r, 'e, 'p, 'id>(
            engine: &'a mut Engine<'r, 'e, 'p, 'id>,
        ) -> Option<Flowing<'a, 'r, 'e, 'p, 'id>> {
            match engine.data::<Part<'r, 'e, 'p, 'id>>() {
                DataPlace::Flowing(data) => Some(data),
                DataPlace::Rested(_) | DataPlace::Stopped(_) => None,
            }
        }

        /// The place in which a key came is back, once the engine wrote that key. There is one for
        /// both interfaces, so every peer of the radio is asked, the other's too.
        fn keys_home(on: &mut On<'_, '_, '_, '_, '_>) {
            for peer in Peer::<PEERS>::every() {
                if let Some(room) = on.engine.key_room(peer) {
                    on.ends.told.key = crate::ends::Crossing::Home(room);
                }
            }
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

        /// The interface's data flows.
        pub(crate) fn flows<'r, 'e, 'p, 'id>(
            engine: &mut Engine<'r, 'e, 'p, 'id>,
            live: &oer_protocols_ieee80211_contracts_lower_mac::LiveRunning<'id>,
        ) {
            if let DataPlace::Rested(rested) = engine.data::<Part<'r, 'e, 'p, 'id>>() {
                let _flowing = rested.flows(live);
            }
        }

        /// The interface's data stops, before the radio does.
        pub(crate) fn stops(on: On<'_, '_, '_, '_, '_>) -> Option<Rest> {
            Some(flowing(on.engine)?.stop(&mut on.ends.turn(on.port, on.now)))
        }

        /// The radio stopped: the places of the interface's data rest.
        pub(crate) fn rests<'r, 'e, 'p, 'id>(on: On<'_, 'r, 'e, 'p, 'id>, stopped: &Stopped<'id>) {
            if let DataPlace::Stopped(data) = on.engine.data::<Part<'r, 'e, 'p, 'id>>() {
                data.rest(stopped, on.port, &mut on.ends.losses);
            }
        }

        /// Link a peer of the interface whose address is `own`, its key written when it has one.
        pub(crate) fn join(
            mut on: On<'_, '_, '_, '_, '_>,
            join: &Join,
            own: [u8; 6],
        ) -> Result<Rest, Refusal> {
            keys_home(&mut on);
            let own = individual(own).ok_or(Refusal::Address)?;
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
            let owed = link(free, (own, other), protection(join.protection), &mut turn)
                .ok_or(Refusal::Address)?;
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
        use oer_protocols_ieee80211_contracts_lower_mac::{GateNow, LiveRunning};
        use oer_protocols_ieee80211_core_datapath::engine::RxRefusals;

        /// The radio runs: the gate opens.
        pub(crate) fn opens<'id>(
            on: On<'_, '_, '_, '_, 'id>,
            live: &LiveRunning<'id>,
        ) -> Option<Rest> {
            let mut data = flowing(on.engine)?;
            let ((), owed) = data.gate(&mut on.ends.turn(on.port, on.now), |gate, port| {
                if let GateNow::Shut(shut) = gate {
                    let _open = shut.open(port, live);
                }
            });
            Some(owed)
        }

        /// The radio's refusals of received frames.
        pub(crate) fn refusals(engine: &mut Engine<'_, '_, '_, '_>) -> Option<RxRefusals> {
            Some(flowing(engine)?.refusals())
        }
    };
}
pub(super) use radio;
