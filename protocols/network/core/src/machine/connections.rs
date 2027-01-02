//! The connections of a core that opens them.

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::Instant;
use oer_protocols_network_wire::ip::IPV4_HEADER_LEN;
use oer_protocols_network_wire::tcp::{self, SegmentSize, Span};

use crate::block::{Block, Pool};
use crate::dhcp::server::Serves;
use crate::dns::Looks;
use crate::groups::Hears;
use crate::interface::is_unicast;
use crate::neighbor::Look;
use crate::tcp::table::{Streams, Wanted};
use crate::tcp::{
    Accepted, ConnectRefused, ConnectionId, ConnectionOptions, Connects, End, ListenOptions,
    ListenRefused, ListenerId, NoBlock, NotEnded, Progress, Read, Stored, WindowBlocks,
    WriteRefused,
};

use super::{Core, NetEvent, Remote};

/// The largest text of a segment in a packet of `mtu` octets (RFC 9293, 3.7.1):
/// less the two headers, their options never counted.
pub(super) fn text_within(mtu: u16) -> SegmentSize {
    const HEADERS: usize = IPV4_HEADER_LEN + tcp::HEADER_LEN;
    SegmentSize::nearest(Span::up_to(usize::from(mtu).saturating_sub(HEADERS)))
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
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// The largest text of a segment that fits the interface.
    pub(super) fn segment_size(&self) -> SegmentSize {
        text_within(self.station.mtu.octets())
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
    X: Connects<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// Open a connection to `remote`: its SYN is owed, and
    /// [`Self::progress`] says when the handshake ended. It keeps its next
    /// hop's neighbor entry for its life, and `window` is the most a peer may
    /// have under way.
    ///
    /// # Errors
    /// [`ConnectRefused`]: nothing moved.
    pub fn connect(
        &mut self,
        now: Instant,
        remote: Remote,
        options: ConnectionOptions,
        window: WindowBlocks,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<ConnectionId<B>, ConnectRefused> {
        let ipv4 = self.usable(now).ok_or(ConnectRefused::NoAddress)?;
        // MUST-46; port 0 is nobody's.
        if !is_unicast(remote.address)
            || self.is_broadcast(remote.address)
            || remote.address == ipv4.address()
            || remote.port == 0
        {
            return Err(ConnectRefused::NotAHost);
        }
        let hop = ipv4
            .next_hop(remote.address)
            .ok_or(ConnectRefused::NoRoute)?;
        let place = self.tcp.vacant()?;
        if self.resolve_for_data(now, hop) == Look::Full {
            return Err(ConnectRefused::NeighborsFull);
        }
        let serial = self.next_serial();
        let wanted = Wanted {
            local: ipv4.address(),
            remote,
            hop,
            options,
            window,
        };
        Ok(self.tcp.open(now, place, wanted, serial, pool))
    }

    /// Listen on `port`: a peer's SYN there begins a handshake, which holds no
    /// place, no block and no neighbor, and a peer that ends it has its
    /// connection. Each handshake has a place free for its end, so none is
    /// refused at it.
    ///
    /// # Errors
    /// [`ListenRefused`]: nothing moved.
    pub fn listen(
        &mut self,
        port: u16,
        options: ListenOptions,
    ) -> Result<ListenerId<B>, ListenRefused> {
        let serial = self.next_serial();
        self.tcp.listen(port, options, serial)
    }

    /// The oldest connection of `id`'s port that nobody was given yet: it is
    /// the caller's from here on, and its window may grow to `window`; one
    /// that is less than [`ListenOptions::window`] changes nothing. One that
    /// ended before is not told.
    pub fn accept(
        &mut self,
        id: &ListenerId<B>,
        window: WindowBlocks,
        pool: &Pool<'m, B, SIZE>,
    ) -> Option<Accepted<B>> {
        let segment = self.segment_size();
        self.tcp.accept(id, window, segment, pool)
    }

    /// Listen no more: the port's handshakes are forgotten, and the
    /// connections nobody was given are reset. Those that were given go on.
    pub fn unlisten(
        &mut self,
        now: Instant,
        id: ListenerId<B>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) {
        let neighbors = &self.neighbors;
        let told = self.tcp.unlisten(
            id,
            |hop| neighbors.hardware(now, hop),
            &mut self.serial,
            pool,
        );
        if told.is_err() {
            report(events, || NetEvent::ReplyDropped);
        }
        self.neighbors_moved();
        self.forget_unneeded();
    }

    /// Give `block` to the stream of `id`, behind what it has. This is the
    /// acceptance point: from here on the block is the connection's until its
    /// octets are acknowledged or it ends, and [`Progress`] says how many
    /// are.
    ///
    /// # Errors
    /// [`WriteRefused`], with the block.
    pub fn write(
        &mut self,
        now: Instant,
        id: &ConnectionId<B>,
        block: Block<'m, B, SIZE>,
    ) -> Result<(), WriteRefused<'m, B, SIZE>> {
        self.tcp.write(now, id, block)
    }

    /// The next text of `id`, in a block that goes back to the pool by
    /// [`Pool::give`].
    ///
    /// # Errors
    /// [`NoBlock`]: there is text, and it needs a block that the pool has not: the
    /// next read after one came back has it.
    pub fn read(
        &mut self,
        id: &ConnectionId<B>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<Read<'m, B, SIZE>, NoBlock> {
        let segment_size = self.segment_size();
        self.tcp.read(id, segment_size, pool)
    }

    /// The application sends no more on `id`: a FIN goes behind what it
    /// gave. Reading goes on until the peer's own.
    pub fn finish(&mut self, now: Instant, id: &ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>) {
        self.tcp.finish(now, id, pool);
        self.forget_unneeded();
    }

    /// End `id` now: its blocks go home, its place is free, and its peer is
    /// told by a RST; if too many answers wait, its next segment is. An end
    /// that came before is given as it was.
    pub fn abort(
        &mut self,
        now: Instant,
        id: ConnectionId<B>,
        pool: &mut Pool<'m, B, SIZE>,
        events: &mut impl EventSink<NetEvent>,
    ) -> End {
        let neighbors = &self.neighbors;
        let (end, told) = self.tcp.abort(
            id,
            |hop| neighbors.hardware(now, hop),
            &mut self.serial,
            pool,
        );
        self.neighbors_moved();
        self.forget_unneeded();
        if told.is_err() {
            report(events, || NetEvent::ReplyDropped);
        }
        end
    }

    /// How `id` stands.
    pub fn progress(&self, id: &ConnectionId<B>) -> Progress {
        self.tcp.progress(id)
    }

    /// The blocks a connection holds of what it was given, and what it
    /// received that nobody read yet.
    pub fn stored(&self, id: &ConnectionId<B>) -> Stored {
        self.tcp.stored(id)
    }

    /// See [`NetworkOwner::leave`](crate::NetworkOwner::leave).
    pub(crate) fn leave(&mut self, id: ConnectionId<B>, pool: &mut Pool<'m, B, SIZE>) -> End {
        self.tcp.leave(id, pool)
    }

    /// The end of `id`, once it ended: its place is free. What it received and
    /// nobody read goes home.
    ///
    /// # Errors
    /// [`NotEnded`], with the connection.
    pub fn take_end(
        &mut self,
        id: ConnectionId<B>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Result<End, NotEnded<B>> {
        self.tcp.take_end(id, pool)
    }
}
