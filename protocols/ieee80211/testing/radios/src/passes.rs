//! The level of an image, a pass at a time, for each set of roles that has an access point: what differs is the
//! engine, the roles' lanes and what is linked.

/// Define `Passes` over the engine and the roles' lanes of a module that has a `Port`, its `PEERS` and its
/// `ACCESS_POINT`.
macro_rules! passes {
    (
        impl [$($lives:lifetime),*] over $Engine:ty, $Lanes:ty;
        linked |$engine:ident| $linked:expr
    ) => {
        /// The level, a pass at a time.
        struct Passes<'a, 'p, 'r, 'u, 'id, E, L, W> {
            radio: radio::Level<'a, 'p, 'id, Scope<'r>, Port<'id>>,
            /// The radio's ends of the roles' lanes.
            lanes: L,
            up: Up<'p, 'u, PEERS>,
            engine: E,
            port: &'a mut Port<'id>,
            parties: Parties,
            /// What stands behind the engine.
            network: W,
            air: Air,
            /// How many chains of more than one frame went.
            aggregates: usize,
            owed: Rest,
            until: Option<Instant>,
            now: Instant,
            woken: Arc<Woken>,
            acted: bool,
        }

        impl<$($lives,)* W: Behind<PEERS>> Passes<'_, 'p, '_, '_, 'id, $Engine, $Lanes, W> {
            fn on(&mut self) -> Option<Channel> {
                let EngineData::Flowing(_) = self.engine.data() else {
                    return None;
                };
                let record = self.port.record().iter().rev();
                record.copied().find_map(|programmed| match programmed {
                    Programmed::Channel(channel) => Some(channel),
                    _ => None,
                })
            }

            fn lands(&mut self, frame: &[u8]) {
                if let Some(on) = self.on() {
                    self.port.land(frame, RxMeta::unavailable(on));
                }
            }

            fn pass(&mut self) -> bool {
                self.port.set_clock(self.now);
                self.network.is_now(self.now);
                self.up.take_read();
                self.woken.0.store(false, Ordering::SeqCst);
                let waker = Waker::from(Arc::clone(&self.woken));
                let cx = &mut Context::from_waker(&waker);
                let came = radio::Came {
                    data: Came::poll(self.port, &mut self.network, cx, self.now)
                        .worked_on(self.engine.reading()),
                    network_stopped: self.network.stopped(),
                };
                let mut turn = Turn::<Port<'_>, (W, (), Up<'_, '_, PEERS>, Nobody)> {
                    port: self.port,
                    network: &mut self.network,
                    events: &mut (),
                    told: &mut self.up,
                    draws: &mut Nobody,
                    now: self.now,
                };
                let owed = self
                    .lanes
                    .take_commands(&mut *self.engine, self.owed, &mut turn);
                let mut others = Others {
                    parties: &mut self.parties,
                    end: |_| {},
                    room: |_| {},
                };
                let served = radio::pass(
                    &mut self.radio,
                    came,
                    &mut *self.engine,
                    owed,
                    &mut turn,
                    &mut others,
                    cx,
                );
                let given = self
                    .lanes
                    .give_ends(&mut *self.engine, served.data, &mut turn);
                self.owed = given.data;
                self.until = served.until;
                let gave = self.up.gave();
                let stops = core::mem::take(&mut self.parties.network_stops);
                if stops.is_raised() {
                    self.network.stops();
                }
                if core::mem::take(&mut self.parties.binding_ends).is_raised() {
                    self.network.binding_ends();
                }
                let mut acted = came != radio::Came::default()
                    || [
                        served.controller,
                        given.controller,
                        gave,
                    ]
                    .into_iter()
                    .any(Signal::is_raised)
                    || self.owed == Rest::Round
                    || stops.is_raised()
                    || self.woken.0.load(Ordering::SeqCst);
                if let Some(ether) = &self.air.ether {
                    ether.holds(Keys::of(&[
                        self.port.interface_state::<oer_protocols_ieee80211_contracts_lower_mac::Station>(),
                        self.port.interface_state::<AccessPointRole>(),
                    ]));
                }
                let went = core::mem::take(self.port.published_mut());
                self.aggregates += went.iter().filter(|went| went.frames.len() > 1).count();
                for frame in went.iter().flat_map(|publication| &publication.frames) {
                    acted = true;
                    let Some(on) = self.on() else { continue };
                    if self.air.goes(self.now, on, frame) {
                        continue;
                    }
                    if frame.get(10..16) == Some(&ACCESS_POINT[..]) {
                        self.air.answered(frame);
                        continue;
                    }
                    if let Some(answer) = self.air.hears(self.now, on, frame) {
                        self.lands(&answer);
                    }
                }
                if let Some(message) = self.air.due(self.now) {
                    acted = true;
                    self.lands(&message);
                }
                acted
            }
        }

        impl<$($lives,)* W: Behind<PEERS>> Level for Passes<'_, 'p, '_, '_, 'id, $Engine, $Lanes, W> {
            fn acts(&mut self, act: Act) {
                match act {
 Act::Stops => self.port.raise(Anomaly::MacFatal),
 Act::MoveFails => self.port.fail_retune(),
 Act::Radio | Act::Station | Act::MoveStays => {}
 }
                self.acted |= self.pass();
            }

            fn serves(&mut self, pace: Pace) -> Signal {
                let mut acted = core::mem::take(&mut self.acted);
                if pace == Pace::One {
                    return did(self.pass() || acted);
                }
                let mut quiet = 0;
                for _ in 0..PASSES {
                    if self.pass() {
                        (acted, quiet) = (true, 0);
                    } else {
                        quiet += 1;
                    }
                    if quiet == 2 {
                        return did(acted);
                    }
                }
                panic!("pass after pass");
            }

            fn until(&mut self) -> Option<Instant> {
                let of = [
                    self.until,
                    self.engine.deadline(),
                    self.port.deadline(),
                    self.air.deadline(),
                    self.network.deadline(),
                ];
                of.into_iter().flatten().min()
            }

            fn is_now(&mut self, now: Instant) {
                self.now = now;
            }

            fn fails_the_next_start(&mut self) {
                self.port.fail_start(StartFailure::Channel);
            }

            fn air(&mut self) -> &mut Air {
                &mut self.air
            }

            fn farewell(&mut self) {
                let farewell = self.air.farewell();
                self.lands(&farewell);
            }

            fn clients_say(&mut self, frames: &[Vec<u8>]) {
                for frame in frames {
                    self.lands(frame);
                }
            }

            fn hears(&mut self, on: Channel, frame: &[u8]) {
                if self.on() == Some(on) {
                    self.port.hear(frame, on);
                }
            }

            fn stands(&mut self) -> Stands {
                let on = matches!(self.engine.data(), EngineData::Flowing(_));
                let $engine = &mut self.engine;
                let linked = $linked;
                let state = self.port.interface_state::<AccessPointRole>();
                Stands {
                    on,
                    linked,
                    serves: state.tsf.is_some(),
                    opened: None,
                }
            }
        }
    };
}

/// The two ends of a lane and its tickets: `$lane` split by `$grant`.
macro_rules! split {
    ($lane:expr, $grant:expr) => {{
        let whole = $lane.split($grant);
        (
            access_point::Receives {
                commands: whole.receive,
                ends: whole.raise,
            },
            access_point::Sends {
                commands: whole.send,
                ends: whole.take,
            },
            whole.tickets,
        )
    }};
}

/// A lane whole again.
macro_rules! whole {
    ($receive:expr, $send:expr, $take:expr, $tickets:expr) => {
        let _whole = Circulation::reunite(
            Ends {
                send: $send,
                receive: $receive,
                take: $take,
            },
            $tickets,
        );
    };
}
