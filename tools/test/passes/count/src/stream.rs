//! The other side of a stream of TCP: it opens the one connection, and from then on answers by itself what any receiver and any
//! sender of a stream answers.
//!
//! What it does, and no more: it acknowledges every other whole segment that comes in order, and the rest of them as nothing more
//! comes; what comes past a gap it keeps, and tells of it at once by selective acknowledgements; and a segment of its own that
//! they show to be lost it sends once more. It ends its half as it is told, and acknowledges our end. It has no timer and no window
//! that closes.
//!
//! SOURCE: RFC 9293, 3.8.6.3 (an acknowledgement of every second segment of full size); RFC 5681, 4.2 (one at once for a segment
//! past a gap, and for the one that fills it); RFC 2018, 4 (the blocks, the last heard first).

use std::collections::VecDeque;

use oer_portable_values_wire::Writer;
use oer_protocols_network_wire::ip::Ipv4Header;
use oer_protocols_network_wire::tcp::{
    Control, Header, SACK_BLOCKS, SackBlock, SackBlocks, Segment, SegmentSize, SequenceNumber,
    SynOptions, Then, Window, WindowField, WindowScale, fill_checksum,
};
use oer_protocols_network_wire::transport::Ports;

use crate::frames::Ends;

/// The text of a whole segment whose header has no options, in octets.
pub(crate) const TEXT: u32 = 1_460;
/// Its first number.
const FIRST: u32 = 1_000;
/// Its window, in octets, is never closed: more than any sender here has under way.
const WINDOW: usize = 256 << 10;

/// Which of the segments that we send together goes lost on its way, behind the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Loss {
    Nothing,
    First,
    Last,
    /// And what we send in its stead too.
    LastTwice,
}

/// How far its own half of the stream is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Half {
    Speaks,
    /// It said its end, by this number.
    Ends(u32),
    Over,
}

/// What becomes of its own first segment of several.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fate {
    Comes,
    /// It goes lost on its way, behind the air.
    IsLost,
}

/// A segment of its own that we did not acknowledge yet.
#[derive(Clone, Copy, Debug)]
struct UnderWay {
    sequence: u32,
    /// Whether it went a second time.
    went_again: bool,
}

/// What it holds past a gap: from the first number to before the second.
type Held = (u32, u32);

#[derive(Debug)]
pub(crate) struct Stream {
    /// The station that it is of.
    station: u8,
    /// Its next number.
    next: u32,
    /// Our next number that it waits for, once it heard our SYN.
    got: Option<u32>,
    /// What it holds past a gap, the last heard first.
    held: Vec<Held>,
    /// The segments in order that it did not acknowledge.
    owes: u8,
    under_way: VecDeque<UnderWay>,
    /// Our segment that goes lost, by its number, and how often it does yet.
    loses: Option<(u32, u8)>,
    /// Its own half, and whether ours has ended.
    half: Half,
    ours_is_over: bool,
    /// Its port: each connection has another.
    port: u16,
    /// The octets in order that came to it since they were last asked for.
    heard: u64,
}

/// Whether `one` comes before `other` in a stream.
const fn is_before(one: u32, other: u32) -> bool {
    one.wrapping_sub(other).cast_signed() < 0
}

/// The option by which it scales its window, and the field that then says it.
const SCALE: WindowScale = WindowScale::of_option(3);

impl Stream {
    pub(crate) const fn new(station: u8, port: u16) -> Self {
        Self {
            station,
            next: FIRST,
            got: None,
            held: Vec::new(),
            owes: 0,
            under_way: VecDeque::new(),
            loses: None,
            half: Half::Speaks,
            ours_is_over: false,
            port,
            heard: 0,
        }
    }

    pub(crate) const fn station(&self) -> u8 {
        self.station
    }

    /// Its SYN, as a packet.
    pub(crate) fn opens(&mut self, ends: &Ends) -> Option<Vec<u8>> {
        let options = SynOptions {
            segment: Some(SegmentSize::constant::<1_460>()),
            scale: Some(SCALE),
            sack: true,
        };
        let packet = self.packet(ends, Control::Synchronize(options), self.next, 0);
        self.next = self.next.wrapping_add(1);
        packet
    }

    /// So many whole segments of its own. The first that `is_lost` never leaves it, and it knows that as little as we do.
    pub(crate) fn says(&mut self, ends: &Ends, count: u32, first: Fate) -> Option<Vec<Vec<u8>>> {
        let mut packets = Vec::new();
        for at in 0..count {
            let sequence = self.next;
            self.next = sequence.wrapping_add(TEXT);
            self.under_way.push_back(UnderWay {
                sequence,
                went_again: false,
            });
            if at != 0 || first == Fate::Comes {
                packets.push(self.text(ends, sequence)?);
            }
        }
        Some(packets)
    }

    /// Of the next `count` segments of ours `loss` is lost behind the air.
    pub(crate) fn loses(&mut self, count: u32, loss: Loss) {
        let last = count.saturating_sub(1).wrapping_mul(TEXT);
        let (at, times) = match loss {
            Loss::Nothing => return,
            Loss::First => (0, 1),
            Loss::Last => (last, 1),
            Loss::LastTwice => (last, 2),
        };
        self.loses = self.got.map(|got| (got.wrapping_add(at), times));
    }

    /// It says its end, behind all that it said.
    pub(crate) fn ends(&mut self, ends: &Ends) -> Option<Vec<u8>> {
        let (then, sacks) = (Then::End, SackBlocks::NONE);
        let packet = self.packet(ends, Control::Stream { then, sacks }, self.next, 0);
        self.half = Half::Ends(self.next);
        self.next = self.next.wrapping_add(1);
        packet
    }

    /// Whether both halves have ended, and each end was acknowledged.
    pub(crate) fn is_over(&self) -> bool {
        self.half == Half::Over && self.ours_is_over
    }

    /// Whether a side of it has ended, or both.
    pub(crate) fn is_ending(&self) -> bool {
        self.half != Half::Speaks || self.ours_is_over
    }

    /// Whether all that it said was acknowledged.
    pub(crate) fn has_its_acknowledgement(&self) -> bool {
        self.under_way.is_empty() && !matches!(self.half, Half::Ends(_))
    }

    /// Whether our segment from `sequence` on goes lost.
    fn is_lost(&mut self, sequence: u32) -> bool {
        match &mut self.loses {
            Some((at, times)) if *at == sequence && *times != 0 => {
                *times = times.saturating_sub(1);
                true
            }
            _ => false,
        }
    }

    /// A packet of ours with a segment comes to it: what it answers.
    ///
    /// # Errors
    ///
    /// It is none that a stream that goes well has.
    pub(crate) fn hears(
        &mut self,
        ends: &Ends,
        packet: &[u8],
    ) -> Result<Vec<Vec<u8>>, &'static str> {
        let ip = Ipv4Header::parse(packet).map_err(|_| "a packet of ours is none of IPv4")?;
        let segment = Segment::parse(ip.payload()).map_err(|_| "a segment of ours is none")?;
        let sequence = segment.fields.sequence.get();
        let (then, sacks) = match segment.fields.control {
            Control::Reset => return Err("the connection was reset"),
            Control::Synchronize(_) => {
                self.got = Some(sequence.wrapping_add(1));
                return Ok(self.acknowledges(ends).into_iter().collect());
            }
            Control::Stream { then, sacks } => (then, sacks),
        };
        let mut answers = Vec::new();
        if let Some(to) = segment.fields.acknowledgement {
            let is_left = |of: &UnderWay| is_before(to.get(), of.sequence.wrapping_add(TEXT));
            self.under_way.retain(is_left);
            if let Half::Ends(at) = self.half
                && is_before(at, to.get())
            {
                self.half = Half::Over;
            }
            let past = sacks.as_slice().first().map(|block| block.right.get());
            if let Some(past) = past {
                answers.extend(self.again(ends, past));
            }
        }
        let octets = u32::try_from(segment.text.len()).map_err(|_| "a segment has its end")?;
        let to = sequence.wrapping_add(octets);
        if octets != 0 && self.got.is_some_and(|got| !is_before(got, to)) {
            return Err("a segment came twice");
        }
        if octets != 0 {
            if self.is_lost(sequence) {
                return Ok(answers);
            }
            answers.extend(self.takes(ends, sequence, octets));
        }
        // An end that stands past a gap comes again.
        if then == Then::End && self.got == Some(to) {
            self.got = Some(to.wrapping_add(1));
            self.ours_is_over = true;
            answers.extend(self.acknowledges(ends));
        }
        Ok(answers)
    }

    /// Nothing more comes for now: the acknowledgement that it still owes.
    pub(crate) fn rests(&mut self, ends: &Ends) -> Option<Vec<u8>> {
        (self.owes != 0).then(|| self.acknowledges(ends)).flatten()
    }

    /// The octets in order that came since the last time that this was asked.
    pub(crate) const fn heard(&mut self) -> u64 {
        core::mem::replace(&mut self.heard, 0)
    }

    /// The first of its own, once more, if we told of what is `past` it.
    fn again(&mut self, ends: &Ends, past: u32) -> Option<Vec<u8>> {
        let first = self.under_way.front_mut()?;
        if first.went_again || !is_before(first.sequence, past) {
            return None;
        }
        first.went_again = true;
        let sequence = first.sequence;
        self.text(ends, sequence)
    }

    /// So many octets of ours from `sequence` on: its acknowledgement, if that is due at once.
    fn takes(&mut self, ends: &Ends, sequence: u32, octets: u32) -> Option<Vec<u8>> {
        let got = self.got?;
        let to = sequence.wrapping_add(octets);
        if is_before(got, sequence) {
            self.holds((sequence, to));
            return self.acknowledges(ends);
        }
        let mut end = to;
        let fills = !self.held.is_empty();
        while let Some(at) = self
            .held
            .iter()
            .position(|(from, _)| !is_before(end, *from))
        {
            let (_, to) = self.held.remove(at);
            if is_before(end, to) {
                end = to;
            }
        }
        self.heard = self.heard.saturating_add(end.wrapping_sub(got).into());
        self.got = Some(end);
        self.owes = self.owes.saturating_add(1);
        (fills || self.owes >= 2)
            .then(|| self.acknowledges(ends))
            .flatten()
    }

    /// It holds `range` past a gap, with what touches it.
    fn holds(&mut self, range: Held) {
        let (mut from, mut to) = range;
        self.held.retain(|(left, right)| {
            let is_apart = is_before(to, *left) || is_before(*right, from);
            if !is_apart {
                if is_before(*left, from) {
                    from = *left;
                }
                if is_before(to, *right) {
                    to = *right;
                }
            }
            is_apart
        });
        self.held.insert(0, (from, to));
    }

    fn acknowledges(&mut self, ends: &Ends) -> Option<Vec<u8>> {
        self.owes = 0;
        let mut sacks = SackBlocks::NONE;
        for (from, to) in self.held.iter().take(SACK_BLOCKS) {
            let (left, right) = (SequenceNumber::new(*from), SequenceNumber::new(*to));
            sacks.push(SackBlock { left, right }).ok()?;
        }
        let then = Then::More;
        self.packet(ends, Control::Stream { then, sacks }, self.next, 0)
    }

    fn text(&self, ends: &Ends, sequence: u32) -> Option<Vec<u8>> {
        let (then, sacks) = (Then::Push, SackBlocks::NONE);
        self.packet(ends, Control::Stream { then, sacks }, sequence, TEXT)
    }

    fn packet(&self, ends: &Ends, control: Control, sequence: u32, text: u32) -> Option<Vec<u8>> {
        let window = Window::at_most(WINDOW);
        let header = Header {
            ports: Ports {
                source: self.port,
                destination: ends.port,
            },
            sequence: SequenceNumber::new(sequence),
            acknowledgement: self.got.map(SequenceNumber::new),
            // That of a SYN is never scaled.
            window: match control {
                Control::Synchronize(_) => WindowField::new(u16::MAX),
                _ => window.field(SCALE),
            },
            control,
        };
        let mut segment = vec![0; header.length().get()];
        header.write(&mut Writer::new(&mut segment)).ok()?;
        let whole = segment.len().checked_add(usize::try_from(text).ok()?)?;
        segment.resize(whole, 5);
        let sum = ends.pseudo_header(u16::try_from(whole).ok()?);
        let sum = sum.with(&segment);
        fill_checksum(&mut segment, sum).ok()?;
        ends.segment(&segment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::Way;
    use oer_protocols_network_wire::checksum::Checksum;

    const ENDS: Ends = Ends {
        own: [2, 0, 0, 0, 0, 1],
        own_ip: [192, 0, 2, 1],
        station: [2, 0, 0, 0, 1, 3],
        station_ip: [192, 0, 2, 5],
        port: 7,
        way: Way::ToTheSystem,
    };
    /// Our own first number.
    const OURS: u32 = u32::MAX - 2_000;

    /// A segment of ours, as the network would send it, by the writer of the other side.
    fn of_ours(control: Control, sequence: u32, got: u32, text: u32) -> Vec<u8> {
        let mut writes = Stream::new(0, 9);
        writes.got = Some(got);
        writes.packet(&ENDS, control, sequence, text).unwrap()
    }

    /// The numbers of a packet: its own, what it acknowledges, the octets of its text, and its blocks.
    fn read(packet: &[u8]) -> (u32, u32, usize, Vec<(u32, u32)>) {
        let ip = Ipv4Header::parse(packet).unwrap();
        let segment = Segment::parse(ip.payload()).unwrap();
        let sacks = match segment.fields.control {
            Control::Stream { sacks, .. } => sacks,
            _ => SackBlocks::NONE,
        };
        let blocks = sacks.as_slice().iter();
        (
            segment.fields.sequence.get(),
            segment
                .fields
                .acknowledgement
                .map_or(0, SequenceNumber::get),
            segment.text.len(),
            blocks.map(|of| (of.left.get(), of.right.get())).collect(),
        )
    }

    const fn streams(sacks: SackBlocks) -> Control {
        let then = Then::More;
        Control::Stream { then, sacks }
    }

    /// The connection as it stands open, its own next number being behind its SYN.
    fn open() -> Stream {
        let mut stream = Stream::new(0, 9);
        let syn = stream.opens(&ENDS).unwrap();
        assert!(Checksum::new().with(&syn[..20]).verifies());
        let answers = stream.hears(
            &ENDS,
            &of_ours(
                Control::Synchronize(SynOptions::default()),
                OURS,
                FIRST + 1,
                0,
            ),
        );
        let answers = answers.unwrap();
        assert_eq!(read(&answers[0]), (FIRST + 1, OURS + 1, 0, vec![]));
        stream
    }

    fn text_of_ours(at: u32) -> Vec<u8> {
        let sequence = OURS.wrapping_add(1).wrapping_add(at * TEXT);
        of_ours(streams(SackBlocks::NONE), sequence, FIRST + 1, TEXT)
    }

    /// Every other segment is acknowledged, over the end of the numbers too, and the odd one as nothing more comes.
    #[test]
    fn what_comes_in_order_is_acknowledged_by_twos() {
        let mut stream = open();
        let mut acknowledged = Vec::new();
        for at in 0..3 {
            let answers = stream.hears(&ENDS, &text_of_ours(at)).unwrap();
            acknowledged.extend(answers.iter().map(|packet| read(packet).1));
        }
        let to = |at: u32| OURS.wrapping_add(1).wrapping_add(at * TEXT);
        assert_eq!(acknowledged, [to(2)]);
        assert_eq!(read(&stream.rests(&ENDS).unwrap()).1, to(3));
        assert!(stream.rests(&ENDS).is_none());
        assert_eq!((stream.heard(), stream.heard()), (3 * 1_460, 0));
    }

    /// Each segment past a gap is told of at once by its range, and the one that fills it has all of them acknowledged.
    #[test]
    fn a_lost_segment_of_ours_is_told_by_what_came_behind_it() {
        let mut stream = open();
        stream.loses(4, Loss::First);
        let to = |at: u32| OURS.wrapping_add(1).wrapping_add(at * TEXT);
        assert!(stream.hears(&ENDS, &text_of_ours(0)).unwrap().is_empty());
        for at in 1..4 {
            let answers = stream.hears(&ENDS, &text_of_ours(at)).unwrap();
            let (_, got, _, blocks) = read(&answers[0]);
            assert_eq!((got, blocks), (to(0), vec![(to(1), to(at + 1))]));
        }
        assert_eq!(stream.heard(), 0);
        let answers = stream.hears(&ENDS, &text_of_ours(0)).unwrap();
        assert_eq!(read(&answers[0]), (FIRST + 1, to(4), 0, vec![]));
        assert_eq!(stream.heard(), 4 * 1_460);
    }

    /// Its own lost one goes once more as a block tells of what is past it, and once alone.
    #[test]
    fn a_lost_segment_of_its_own_goes_again_once() {
        let mut stream = open();
        let went = stream.says(&ENDS, 4, Fate::IsLost).unwrap();
        let from = |at: u32| FIRST + 1 + at * TEXT;
        let numbers: Vec<u32> = went.iter().map(|packet| read(packet).0).collect();
        assert_eq!(numbers, [from(1), from(2), from(3)]);
        let tells = |got: u32, block: Option<(u32, u32)>| {
            let mut sacks = SackBlocks::NONE;
            if let Some((left, right)) = block {
                let (left, right) = (SequenceNumber::new(left), SequenceNumber::new(right));
                sacks.push(SackBlock { left, right }).unwrap();
            }
            of_ours(streams(sacks), OURS + 1, got, 0)
        };
        let told = tells(from(0), Some((from(1), from(2))));
        let answers = stream.hears(&ENDS, &told).unwrap();
        assert_eq!(read(&answers[0]).0, from(0));
        let told = tells(from(0), Some((from(1), from(4))));
        assert!(stream.hears(&ENDS, &told).unwrap().is_empty());
        assert!(
            stream
                .hears(&ENDS, &tells(from(4), None))
                .unwrap()
                .is_empty()
        );
        assert!(stream.under_way.is_empty());
    }

    /// What it has and acknowledged never comes again where nothing was lost: a probe that nobody needed is no part of a price.
    #[test]
    fn a_segment_that_comes_twice_is_refused() {
        let mut stream = open();
        assert!(stream.hears(&ENDS, &text_of_ours(0)).is_ok());
        let again = stream.hears(&ENDS, &text_of_ours(0));
        assert_eq!(again.unwrap_err(), "a segment came twice");
    }

    /// The last of four is lost as often as is said, and comes then; what is before it comes as it goes.
    #[test]
    fn the_last_is_lost_once_or_twice() {
        for (loss, times) in [(Loss::Last, 1), (Loss::LastTwice, 2)] {
            let mut stream = open();
            stream.loses(4, loss);
            for at in 0..3 {
                stream.hears(&ENDS, &text_of_ours(at)).unwrap();
            }
            for _ in 0..times {
                assert!(stream.hears(&ENDS, &text_of_ours(3)).unwrap().is_empty());
            }
            assert_eq!(stream.heard(), 3 * 1_460);
            stream.hears(&ENDS, &text_of_ours(3)).unwrap();
            assert_eq!(stream.heard(), 1_460);
        }
    }

    /// A stream is over as each side has said its end and has had the other's word of it.
    #[test]
    fn a_stream_is_over_by_both_its_ends() {
        let mut stream = open();
        let packet = stream.ends(&ENDS).unwrap();
        assert_eq!(read(&packet).0, FIRST + 1);
        assert!(!stream.has_its_acknowledgement());
        let (then, sacks) = (Then::End, SackBlocks::NONE);
        let end = of_ours(Control::Stream { then, sacks }, OURS + 1, FIRST + 1, 0);
        let answers = stream.hears(&ENDS, &end).unwrap();
        assert_eq!(read(&answers[0]).1, OURS + 2);
        assert!(!stream.is_over());
        let acknowledges = of_ours(streams(SackBlocks::NONE), OURS + 2, FIRST + 2, 0);
        stream.hears(&ENDS, &acknowledges).unwrap();
        assert!(stream.is_over() && stream.has_its_acknowledgement());
    }

    #[test]
    fn a_reset_is_no_end_of_a_go() {
        let reset = of_ours(Control::Reset, OURS + 1, FIRST + 1, 0);
        assert_eq!(
            open().hears(&ENDS, &reset).unwrap_err(),
            "the connection was reset"
        );
    }
}
