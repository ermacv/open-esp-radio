//! The questions of names, in the core that they go from.

use oer_portable_time_values::Instant;
use oer_protocols_network_wire::dns::Name;

use crate::dhcp::Servers;
use crate::dhcp::server::Serves;
use crate::dns::{Around, Asker, Looked, Looks, Names};
use crate::groups::Hears;
use crate::neighbor::Look;
use crate::tcp::noted::Has;
use crate::tcp::table::Streams;

use super::Core;

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// Go on with the questions of names at `now`: one that waited for an address begins, and one whose server had its time
    /// is the next server's. Each asks for its neighbor as a datagram does.
    #[inline(always)]
    pub(super) fn names_go_on(&mut self, now: Instant) {
        if N::PLACES == Has::Something {
            self.questions_go_on(now);
        }
    }

    /// See [`Self::names_go_on`]: apart from the turn's own path.
    #[inline(never)]
    fn questions_go_on(&mut self, now: Instant) {
        let ipv4 = self.usable(now);
        let sockets = &self.sockets;
        let mut around = Around {
            ipv4,
            leased: self.address.client().map(|client| {
                let lease = client.lease();
                lease.map_or(Servers::NONE, |lease| lease.dns)
            }),
            serials: &mut self.serial,
        };
        self.names.go_on(now, &mut around, |port| {
            sockets
                .iter()
                .any(|socket| socket.opened.port() == Some(port))
        });
        let mut owed = self.names.owed_after(None);
        while let Some(question) = owed {
            // A full table leaves it unasked for, and the next server's turn comes in its time.
            let _: Look<NEIGHBORS> = self.resolve_for_data(now, question.hop);
            owed = self.names.owed_after(Some(question.serial));
        }
    }
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, &'m mut Names<'m, B>, G>
{
    /// Ask for the addresses of `name`, for `asker`: what it asked before is given up. The
    /// question is accepted here, and waits where the interface has no address yet. Its end comes
    /// by [`Self::looked`], once.
    pub fn look_up(&mut self, now: Instant, asker: &Asker<B>, name: Name<'_>) {
        self.names.ask(asker, name);
        self.names_go_on(now);
    }

    /// How the question of `asker` ended; `None`: it did not yet, or that was taken.
    pub fn looked(&mut self, asker: &Asker<B>) -> Option<Looked> {
        self.names.take(asker)
    }

    /// Nobody waits for what `asker` asked. An answer to it is a datagram for nobody.
    pub fn look_no_more(&mut self, asker: &Asker<B>) {
        self.names.give_up(asker);
        self.forget_unneeded();
    }
}
