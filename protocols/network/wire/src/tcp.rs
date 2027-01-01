//! TCP segments: the header, its options, and the text behind them.
//!
//! SOURCE: RFC 9293, 3.1 (Header Format) and 3.2 (Specific Option
//! Definitions); RFC 7323, 2.2 (Window Scale Option); RFC 2018, 2
//! (Sack-Permitted Option) and 3 (Sack Option Format).
//!
//! A parse does not check the checksum: its reader sums the text as it copies
//! it, and [`Segment::header`] and the pseudo header before it.
//!
//! The control bits are read in RFC 9293's order of processing (3.10.7), so a
//! segment is one of three: a reset whatever else it says, else a SYN, else a
//! piece of the stream. A FIN beside a SYN is not told: nobody acknowledges
//! it, and its peer sends it again.
//!
//! DEPARTURE: RFC 9293, 3.8.5 (MUST-30 to MUST-33), has the application
//! signalled of urgent data. The URG bit and the urgent pointer are not told
//! here, and never written; the octets are read as the stream's others. The
//! same clause tells applications not to use the mechanism (SHLD-13), as
//! middleboxes and stacks disagree about it. The owner's word, 2026-12-22.

use core::num::NonZeroU16;

use oer_portable_values_bounded::Length;
use oer_portable_values_wire::{Error, Reader, Writer, octet_code};

use crate::checksum::Checksum;
use crate::transport::Ports;

mod sequence;
mod window;

pub use sequence::{SequenceNumber, Span, SpanTooLong, Way};
pub use window::{Window, WindowField, WindowScale};

/// SOURCE: RFC 9293, 3.1: the fields before the options.
pub const HEADER_LEN: usize = 20;
/// SOURCE: RFC 9293, 3.1: the Data Offset counts fifteen words at most.
pub const MAX_HEADER_LEN: usize = 60;
/// The octets of options in a header, their padding with them.
pub type OptionsLength = Length<{ MAX_HEADER_LEN - HEADER_LEN }>;
/// SOURCE: RFC 2018, 3: what 40 octets of options hold.
pub const SACK_BLOCKS: usize = 4;

oer_portable_values_wire::bitfield! {
    /// The fields before the options.
    /// SOURCE: RFC 9293, 3.1, Figure 1 (TCP Header Format).
    struct Fixed[20] (big) {
        source, with_source: {u16} = 144..160;
        destination, with_destination: {u16} = 128..144;
        sequence, with_sequence: {u32} = 96..128;
        acknowledgement, with_acknowledgement: {u32} = 64..96;
        words, with_words: u8 = 60..64;
        reserved, with_reserved: u8 = 56..60;
        cwr, with_cwr: bool = 55..56;
        ece, with_ece: bool = 54..55;
        urg, with_urg: bool = 53..54;
        ack, with_ack: bool = 52..53;
        psh, with_psh: bool = 51..52;
        rst, with_rst: bool = 50..51;
        syn, with_syn: bool = 49..50;
        fin, with_fin: bool = 48..49;
        window, with_window: {u16} = 32..48;
        checksum, with_checksum: {u16} = 16..32;
        urgent, with_urgent: {u16} = 0..16;
    }
}

octet_code! { "oer_protocols_network_wire::tcp";
    /// The kind of an option: any octet, some of them named.
    OptionKind {
        /// SOURCE: RFC 9293, 3.2 (End of Option List Option).
        END = 0,
        /// SOURCE: RFC 9293, 3.2 (No-Operation Option).
        NO_OPERATION = 1,
        /// SOURCE: RFC 9293, 3.2 (Maximum Segment Size Option).
        MAXIMUM_SEGMENT_SIZE = 2,
        /// SOURCE: RFC 7323, 2.2 (Window Scale Option).
        WINDOW_SCALE = 3,
        /// SOURCE: RFC 2018, 2 (Sack-Permitted Option).
        SACK_PERMITTED = 4,
        /// SOURCE: RFC 2018, 3 (Sack Option Format).
        SACK = 5,
    }
}

oer_portable_values_wire::bitfield! {
    /// What an ICMP message quotes of a segment at least: its first eight
    /// octets (RFC 792).
    /// SOURCE: RFC 9293, 3.1, Figure 1 (TCP Header Format).
    struct Front[8] (big) {
        source, with_source: {u16} = 48..64;
        destination, with_destination: {u16} = 32..48;
        sequence, with_sequence: {u32} = 0..32;
    }
}

/// Which segment an ICMP message is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuotedSegment {
    pub ports: Ports,
    pub sequence: SequenceNumber,
}

impl QuotedSegment {
    /// The front of the segment `quoted` begins with, or `None` if it is cut
    /// before that.
    #[must_use]
    pub fn parse(quoted: &[u8]) -> Option<Self> {
        let front = Front::from_bytes(*quoted.first_chunk()?);
        Some(Self {
            ports: Ports {
                source: front.source(),
                destination: front.destination(),
            },
            sequence: SequenceNumber::new(front.sequence()),
        })
    }
}

oer_portable_values_wire::bitfield! {
    /// The value of the Maximum Segment Size option.
    /// SOURCE: RFC 9293, 3.2 (Maximum Segment Size Option).
    struct MssValue[2] (big) {
        octets, with_octets: {u16} = 0..16;
    }
}

oer_portable_values_wire::bitfield! {
    /// One block of the SACK option.
    /// SOURCE: RFC 2018, 3 (Sack Option Format).
    struct SackEdges[8] (big) {
        left, with_left: {u32} = 32..64;
        right, with_right: {u32} = 0..32;
    }
}

/// The octets of one block in the SACK option.
const SACK_BLOCK_LEN: usize = size_of::<[u32; 2]>();

/// A segment that cannot be TCP's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TcpError {
    /// Fewer octets than the header before its options.
    Truncated,
    /// The Data Offset is below that header or past the octets given.
    Offset,
    /// An option of a length it cannot have, or one that runs past the
    /// header.
    ///
    /// DEPARTURE: RFC 9293, 3.1 (MUST-7), suggests a reset of the connection. The
    /// segment is refused whole and nothing else happens, as one bad header
    /// proves nothing of who sent it. The owner's word, 2026-12-22.
    Option,
}

/// The largest text of a segment, an octet at least.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SegmentSize(NonZeroU16);

impl SegmentSize {
    /// What a peer without the option takes over IPv4.
    /// SOURCE: RFC 9293, 3.7.1 (MUST-15).
    pub const DEFAULT_IPV4: Self = Self::constant::<536>();

    /// `octets` octets, or `None` for none: no text goes in such segments.
    #[must_use]
    pub const fn new(octets: u16) -> Option<Self> {
        match NonZeroU16::new(octets) {
            Some(octets) => Some(Self(octets)),
            None => None,
        }
    }

    /// `OCTETS` octets.
    #[must_use]
    pub const fn constant<const OCTETS: u16>() -> Self {
        const {
            match Self::new(OCTETS) {
                Some(size) => size,
                None => panic!("a segment has an octet of text at least"),
            }
        }
    }

    /// `text`, or the nearest a segment can have.
    #[must_use]
    #[optimize(speed)] pub fn nearest(text: Span) -> Self {
        let octets = u16::try_from(text.get()).unwrap_or(u16::MAX);
        Self(NonZeroU16::new(octets).unwrap_or(NonZeroU16::MIN))
    }

    /// What is left of it beside `options`, an octet at least (RFC 9293, 3.7.1).
    #[must_use]
    #[optimize(speed)] pub fn beside(self, options: OptionsLength) -> Self {
        Self::nearest(self.span().less(Span::of(options)))
    }

    /// The octets.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0.get()
    }

    /// The numbers they take.
    #[must_use]
    pub const fn span(self) -> Span {
        Span::of(Length::<{ u16::MAX as usize }>::clamped(
            self.0.get() as usize
        ))
    }
}

/// What a SYN says of its sender.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SynOptions {
    /// The largest segment it takes. An option that says zero says nothing.
    pub segment: Option<SegmentSize>,
    /// It scales windows, its own by this (RFC 7323, 2.2).
    pub scale: Option<WindowScale>,
    /// It reads selective acknowledgements (RFC 2018, 2).
    pub sack: bool,
}

/// Octets a receiver holds past a gap: from `left` to before `right`. A
/// parse checks nothing of the two: what they name is the stream's to say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SackBlock {
    pub left: SequenceNumber,
    pub right: SequenceNumber,
}

/// The blocks of one segment, in their order: the first is of the segment
/// heard last (RFC 2018, 4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SackBlocks {
    blocks: [SackBlock; SACK_BLOCKS],
    count: Length<SACK_BLOCKS>,
}

impl SackBlocks {
    /// None.
    pub const NONE: Self = Self {
        blocks: [SackBlock {
            left: SequenceNumber::new(0),
            right: SequenceNumber::new(0),
        }; SACK_BLOCKS],
        count: Length::ZERO,
    };

    /// Add `block` behind the others.
    ///
    /// # Errors
    /// [`SackBlocksFull`]: a header holds no more.
    pub fn push(&mut self, block: SackBlock) -> Result<(), SackBlocksFull> {
        let place = self
            .blocks
            .get_mut(self.count.get())
            .ok_or(SackBlocksFull)?;
        *place = block;
        self.count = self.count.increment();
        Ok(())
    }

    /// The octets their option takes in a header, its padding with it.
    #[must_use]
    #[optimize(speed)] pub const fn length(&self) -> OptionsLength {
        Self::length_of(self.count)
    }

    /// The octets that the option of `count` blocks takes: who only makes room for them needs
    /// no blocks.
    #[must_use]
    #[optimize(speed)] pub const fn length_of(count: Length<SACK_BLOCKS>) -> OptionsLength {
        const {
            if SACK_BLOCKS * 8 + 4 > MAX_HEADER_LEN - HEADER_LEN {
                panic!("a header holds the blocks");
            }
        }
        match count.get() {
            0 => Length::ZERO,
            blocks => Length::clamped(blocks.saturating_mul(8).saturating_add(4)),
        }
    }

    /// The blocks.
    #[must_use]
    #[optimize(speed)] pub fn as_slice(&self) -> &[SackBlock] {
        self.count.prefix(&self.blocks)
    }
}

impl Default for SackBlocks {
    fn default() -> Self {
        Self::NONE
    }
}

/// [`SACK_BLOCKS`] are there already.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SackBlocksFull;

/// What a segment is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    /// SYN: its sequence number is the stream's initial one.
    Synchronize(SynOptions),
    /// RST.
    Reset,
    /// A piece of the stream, or nothing but an acknowledgement.
    Stream {
        /// What follows the text.
        then: Then,
        /// What the sender holds past a gap.
        sacks: SackBlocks,
    },
}

/// What follows a segment's text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Then {
    /// More of the stream, already given to the sender.
    More,
    /// PSH: nothing the sender has yet.
    Push,
    /// FIN: the stream's end. It implies a push (RFC 9293, 3.10.7.4,
    /// eighth), and both bits are written.
    End,
}

/// The fields of a header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    pub ports: Ports,
    /// SEG.SEQ.
    pub sequence: SequenceNumber,
    /// SEG.ACK, if the ACK bit is set.
    pub acknowledgement: Option<SequenceNumber>,
    /// SEG.WND, not scaled.
    pub window: WindowField,
    pub control: Control,
}

impl Header {
    /// How long the header is, its options and their padding with it.
    #[must_use]
    #[optimize(speed)] pub fn length(&self) -> Length<MAX_HEADER_LEN> {
        let options = match &self.control {
            Control::Synchronize(options) => {
                let mut words = 0;
                for said in [
                    options.segment.is_some(),
                    options.scale.is_some(),
                    options.sack,
                ] {
                    if said {
                        words = 4_usize.saturating_add(words);
                    }
                }
                words
            }
            Control::Reset => 0,
            Control::Stream { sacks, .. } => sacks.length().get(),
        };
        // Three words of a SYN's, or what the blocks take, which is shown to fit.
        Length::clamped(HEADER_LEN.saturating_add(options))
    }

    /// Write the header with its checksum zero: [`fill_checksum`] comes when
    /// the text is summed. Each option takes whole words, No-Operations
    /// before it.
    ///
    /// # Errors
    /// [`Error::Truncated`]: `writer` has not [`Self::length`] octets left.
    #[optimize(speed)] pub fn write(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        let length = self.length().get();
        if writer.remaining() < length {
            return Err(Error::Truncated {
                required: length,
                remaining: writer.remaining(),
            });
        }
        let words = u8::try_from(length >> 2).map_err(|_| Error::ValueOutOfRange)?;
        let fields = Fixed::from_bytes([0; HEADER_LEN])
            .with_source(self.ports.source)
            .with_destination(self.ports.destination)
            .with_sequence(self.sequence.get())
            .with_words(words)
            .map_err(|_| Error::ValueOutOfRange)?
            .with_window(self.window.get());
        let fields = match self.acknowledgement {
            Some(number) => fields.with_ack(true).with_acknowledgement(number.get()),
            None => fields,
        };
        let fields = match self.control {
            Control::Synchronize(_) => fields.with_syn(true),
            Control::Reset => fields.with_rst(true),
            Control::Stream { then, .. } => fields
                .with_psh(then != Then::More)
                .with_fin(then == Then::End),
        };
        writer.write(&fields.to_bytes())?;
        match &self.control {
            Control::Synchronize(options) => write_syn_options(writer, *options),
            Control::Reset => Ok(()),
            Control::Stream { sacks, .. } => write_sacks(writer, sacks.as_slice()),
        }
    }
}

const NOP: u8 = OptionKind::NO_OPERATION.value();

fn write_syn_options(writer: &mut Writer<'_>, options: SynOptions) -> Result<(), Error> {
    if let Some(segment) = options.segment {
        writer.write(&[OptionKind::MAXIMUM_SEGMENT_SIZE.value(), 4])?;
        writer.write(
            &MssValue::from_bytes([0; 2])
                .with_octets(segment.get())
                .to_bytes(),
        )?;
    }
    if options.sack {
        writer.write(&[NOP, NOP, OptionKind::SACK_PERMITTED.value(), 2])?;
    }
    if let Some(scale) = options.scale {
        writer.write(&[NOP, OptionKind::WINDOW_SCALE.value(), 3, scale.shift()])?;
    }
    Ok(())
}

#[optimize(speed)] fn write_sacks(writer: &mut Writer<'_>, blocks: &[SackBlock]) -> Result<(), Error> {
    if blocks.is_empty() {
        return Ok(());
    }
    let length = blocks.len().saturating_mul(8).saturating_add(2);
    let length = u8::try_from(length).map_err(|_| Error::ValueOutOfRange)?;
    writer.write(&[NOP, NOP, OptionKind::SACK.value(), length])?;
    for block in blocks {
        let edges = SackEdges::from_bytes([0; 8])
            .with_left(block.left.get())
            .with_right(block.right.get());
        writer.write(&edges.to_bytes())?;
    }
    Ok(())
}

/// Put `sum` in the checksum field of the header at the front of `segment`:
/// the sum of the pseudo header, that header with the field zero, and the
/// text.
///
/// # Errors
/// [`TcpError::Truncated`]: `segment` holds no header, and stays as it was.
#[optimize(speed)] pub fn fill_checksum(segment: &mut [u8], sum: Checksum) -> Result<(), TcpError> {
    let fixed = segment
        .first_chunk_mut::<HEADER_LEN>()
        .ok_or(TcpError::Truncated)?;
    *fixed = Fixed::from_bytes(*fixed)
        .with_checksum(sum.finish())
        .to_bytes();
    Ok(())
}

/// A segment over the caller's octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Segment<'a> {
    pub fields: Header,
    /// The header's octets, options with them: the checksum covers them
    /// before the text.
    pub header: &'a [u8],
    /// The text.
    pub text: &'a [u8],
}

impl<'a> Segment<'a> {
    /// The segment that fills `octets`, an IP packet's data. Options this
    /// codec does not name are passed over (MUST-6), and one that has no
    /// place in its segment (a window scale without a SYN) says nothing.
    ///
    /// # Errors
    /// [`TcpError`].
    #[optimize(speed)] pub fn parse(octets: &'a [u8]) -> Result<Self, TcpError> {
        let fixed = octets
            .first_chunk::<HEADER_LEN>()
            .ok_or(TcpError::Truncated)?;
        let fixed = Fixed::from_bytes(*fixed);
        let length = usize::from(fixed.words()) << 2;
        let (header, text) = octets.split_at_checked(length).ok_or(TcpError::Offset)?;
        let listed = header.get(HEADER_LEN..).ok_or(TcpError::Offset)?;
        let options = Options::read(listed)?;
        let control = if fixed.rst() {
            Control::Reset
        } else if fixed.syn() {
            Control::Synchronize(options.syn)
        } else {
            Control::Stream {
                then: match (fixed.fin(), fixed.psh()) {
                    (true, _) => Then::End,
                    (false, true) => Then::Push,
                    (false, false) => Then::More,
                },
                // They are seldom there, and are built where they stay.
                sacks: match options.sacks {
                    Sacks::Nothing => SackBlocks::NONE,
                    Sacks::Some => blocks_of(listed)?,
                },
            }
        };
        Ok(Self {
            fields: Header {
                ports: Ports {
                    source: fixed.source(),
                    destination: fixed.destination(),
                },
                sequence: SequenceNumber::new(fixed.sequence()),
                acknowledgement: fixed
                    .ack()
                    .then_some(SequenceNumber::new(fixed.acknowledgement())),
                window: WindowField::new(fixed.window()),
                control,
            },
            header,
            text,
        })
    }

    /// SEG.LEN: the sequence numbers the segment takes, its SYN or FIN with
    /// its text.
    ///
    /// # Errors
    /// [`SpanTooLong`]: a text no IP packet carries.
    #[optimize(speed)] pub fn span(&self) -> Result<Span, SpanTooLong> {
        let control = match self.fields.control {
            Control::Synchronize(_)
            | Control::Stream {
                then: Then::End, ..
            } => Span::ONE,
            Control::Reset
            | Control::Stream {
                then: Then::More | Then::Push,
                ..
            } => Span::ZERO,
        };
        Span::up_to(self.text.len()).and(control)
    }
}

/// What the options of one header say that this codec names.
#[derive(Default)]
struct Options {
    syn: SynOptions,
    sacks: Sacks,
}

/// Whether a header has selective acknowledgements.
#[derive(Clone, Copy, Default)]
enum Sacks {
    #[default]
    Nothing,
    Some,
}

impl Options {
    /// Read the options' octets, up to the end of the list; each is as long as its kind may be. One said twice counts as
    /// said last.
    #[optimize(speed)] fn read(octets: &[u8]) -> Result<Self, TcpError> {
        let mut options = Self::default();
        each_option(octets, |kind, value| options.take(kind, value))?;
        Ok(options)
    }

    fn take(&mut self, kind: OptionKind, value: &[u8]) -> Result<(), TcpError> {
        match (kind, value) {
            (OptionKind::MAXIMUM_SEGMENT_SIZE, [high, low]) => {
                self.syn.segment = SegmentSize::new(MssValue::from_bytes([*high, *low]).octets());
            }
            (OptionKind::WINDOW_SCALE, [shift]) => {
                self.syn.scale = Some(WindowScale::of_option(*shift));
            }
            (OptionKind::SACK_PERMITTED, []) => self.syn.sack = true,
            (OptionKind::SACK, blocks) => {
                if !blocks.len().is_multiple_of(SACK_BLOCK_LEN) {
                    return Err(TcpError::Option);
                }
                self.sacks = Sacks::Some;
            }
            (
                OptionKind::MAXIMUM_SEGMENT_SIZE
                | OptionKind::WINDOW_SCALE
                | OptionKind::SACK_PERMITTED,
                _,
            ) => return Err(TcpError::Option),
            _ => {}
        }
        Ok(())
    }
}

/// Give `take` each option of the list `octets` with its value, up to the list's end. An option may begin at any octet
/// (MUST-64).
#[optimize(speed)] fn each_option(
    octets: &[u8],
    mut take: impl FnMut(OptionKind, &[u8]) -> Result<(), TcpError>,
) -> Result<(), TcpError> {
    let mut reader = Reader::new(octets);
    while let Ok(kind) = reader.u8() {
        let kind = OptionKind::new(kind);
        match kind {
            OptionKind::END => break,
            OptionKind::NO_OPERATION => continue,
            _ => {}
        }
        // The length counts its own octet and the kind's.
        let value = reader
            .u8()
            .ok()
            .and_then(|length| usize::from(length).checked_sub(2))
            .and_then(|length| reader.take(length).ok())
            .ok_or(TcpError::Option)?;
        take(kind, value)?;
    }
    Ok(())
}

/// The selective acknowledgements of the options `octets`, in their order.
#[cold]
fn blocks_of(octets: &[u8]) -> Result<SackBlocks, TcpError> {
    let mut sacks = SackBlocks::NONE;
    each_option(octets, |kind, value| {
        if kind != OptionKind::SACK {
            return Ok(());
        }
        let mut reader = Reader::new(value);
        while !reader.is_empty() {
            let edges = SackEdges::from_bytes(reader.read().map_err(|_| TcpError::Option)?);
            let block = SackBlock {
                left: SequenceNumber::new(edges.left()),
                right: SequenceNumber::new(edges.right()),
            };
            sacks
                .push(block)
                .map_err(|SackBlocksFull| TcpError::Option)?;
        }
        Ok(())
    })?;
    Ok(sacks)
}

#[cfg(test)]
mod tests;
