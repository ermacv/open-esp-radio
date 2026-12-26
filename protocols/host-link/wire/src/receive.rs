//! The frames in a stream of octets.

use core::cell::Cell;

use zeroize::Zeroize;

use crate::body::{Asked, BodyError, Kind, Sent};
use crate::frame::{AROUND, CRC32C, Check, Head, HeadField, VERSION};
use crate::stuffing::Unstuffed;

/// Why the octets between two zeros are no frame of ours. The first three are said of any
/// other octets too, the ROM's text among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Broken {
    /// Longer than the receiver holds. The octets are given in parts as they come.
    Overlong,
    /// The stuffing ends in the middle of a block, or the piece is shorter than a frame.
    Torn,
    /// The check is another.
    Corrupt,
    /// A whole frame of another version.
    Version(u8),
    /// A whole frame of a kind that this version does not have.
    Kind(u8),
}

/// A whole frame as it was heard. Its body is read as what its side says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame<'a> {
    pub head: Head,
    pub kind: Kind,
    pub body: &'a [u8],
}

impl<'a> Frame<'a> {
    /// What the device says by it.
    ///
    /// # Errors
    ///
    /// The kind is none of a device's, or the body is not one of its kind.
    pub fn sent(&self) -> Result<Sent<'a>, BodyError> {
        Sent::read(self.kind, self.body)
    }

    /// What the host says by it.
    ///
    /// # Errors
    ///
    /// The kind is none of a host's, or the body is not one of its kind.
    pub fn asked(&self) -> Result<Asked<'a>, BodyError> {
        Asked::read(self.kind, self.body)
    }
}

/// What stood between two zeros.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Piece<'a> {
    Frame(Frame<'a>),
    /// No frame, and its octets as they came.
    Other(Broken, &'a [u8]),
}

/// Of which part of a piece the octets are that come next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Part {
    First,
    /// Earlier octets of the piece did not fit, and were given.
    Later,
}

/// What lies in the receiver's place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Holds {
    /// The first `length` octets of the part that is coming.
    Coming { length: usize, part: Part },
    /// A piece of `length` octets that was lent. The octets behind it begin `next`.
    Lent { length: usize, next: Part },
}

/// Finds the frames in a stream. It holds one piece of at most `N` octets, which
/// [`framed`](crate::framed) counts with its two zeros.
pub struct Receiver<const N: usize> {
    pub(crate) place: [u8; N],
    holds: Holds,
}

impl<const N: usize> Default for Receiver<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Receiver<N> {
    pub const fn new() -> Self {
        const {
            if N == 0 {
                panic!("a receiver holds an octet at the least");
            }
        }
        Self {
            place: [0; N],
            holds: Holds::Coming {
                length: 0,
                part: Part::First,
            },
        }
    }

    /// The next piece that `octets` of the stream end; none once they are all taken. What is
    /// left of them is the next call's.
    ///
    /// The piece is lent from the receiver's place, where a frame's body was unstuffed over
    /// itself: nothing is copied, and it stands for as long as its borrower needs it. The next
    /// call erases it, since a request may hold a secret.
    pub fn next(&mut self, octets: &mut &[u8]) -> Option<Piece<'_>> {
        let (mut length, mut part) = match self.holds {
            Holds::Coming { length, part } => (length, part),
            Holds::Lent { length, next } => {
                self.place
                    .iter_mut()
                    .take(length)
                    .for_each(|octet| octet.zeroize());
                (0, next)
            }
        };
        while let Some((octet, rest)) = octets.split_first() {
            if *octet == 0 {
                *octets = rest;
                let ended = core::mem::replace(&mut part, Part::First);
                if length == 0 {
                    // Nothing stood between two zeros, or a piece ended with its last part.
                    continue;
                }
                self.holds = Holds::Lent { length, next: part };
                let piece = self.place.get_mut(..length)?;
                return Some(match ended {
                    Part::First => read(piece),
                    Part::Later => Piece::Other(Broken::Overlong, piece),
                });
            }
            let Some(slot) = self.place.get_mut(length) else {
                self.holds = Holds::Lent {
                    length,
                    next: Part::Later,
                };
                return Some(Piece::Other(Broken::Overlong, &self.place));
            };
            *slot = *octet;
            length = length.saturating_add(1);
            *octets = rest;
        }
        self.holds = Holds::Coming { length, part };
        None
    }
}

impl<const N: usize> Drop for Receiver<N> {
    fn drop(&mut self) {
        self.place.zeroize();
    }
}

fn read(piece: &mut [u8]) -> Piece<'_> {
    match frame(piece) {
        Err(broken) => Piece::Other(broken, piece),
        Ok((head, kind, length)) => Piece::Frame(Frame {
            head,
            kind,
            // The body lies at the piece's beginning.
            body: piece.get(..length).unwrap_or(&[]),
        }),
    }
}

/// Whether a frame of ours may begin with `piece`, which stands behind a zero. No text does whose
/// second octet is a letter, a digit or the end of a line.
pub fn may_be_a_frame(piece: &[u8]) -> bool {
    // The first octet is the stuffing's, and behind it stands the head's first, which is no zero.
    match piece {
        [] | [_] => true,
        [_, first, ..] => {
            let head = HeadField::from_bytes([*first, 0, 0, 0]);
            head.version() == VERSION && Kind::of(head.kind()).is_some()
        }
    }
}

/// The frame that `piece` is, its body unstuffed over the piece's own octets. A piece that is
/// none stays as it is.
fn frame(piece: &mut [u8]) -> Result<(Head, Kind, usize), Broken> {
    let cells = Cell::from_mut(&mut *piece).as_slice_of_cells();
    let mut octets = Unstuffed::new(cells);
    let length = octets.by_ref().count();
    let Some(body) = length.checked_sub(AROUND).filter(|_| !octets.torn()) else {
        return Err(Broken::Torn);
    };
    let mut octets = Unstuffed::new(cells);
    let field = HeadField::from_bytes(array(&mut octets));
    let behind = octets.clone();
    let mut crc = CRC32C.digest();
    crc.update(&field.to_bytes());
    for octet in octets.by_ref().take(body) {
        crc.update(&[octet]);
    }
    if Check::from_bytes(array(&mut octets)).crc() != crc.finalize() {
        return Err(Broken::Corrupt);
    }
    if field.version() != VERSION {
        return Err(Broken::Version(field.version().get()));
    }
    let kind = Kind::of(field.kind()).ok_or(Broken::Kind(field.kind().get()))?;
    for (octet, to) in behind.take(body).zip(cells) {
        to.set(octet);
    }
    let head = Head {
        start: field.start(),
        number: field.number(),
    };
    Ok((head, kind, body))
}

/// The next octets, which were counted before.
fn array<const L: usize>(octets: &mut Unstuffed<'_>) -> [u8; L] {
    core::array::from_fn(|_| octets.next().unwrap_or(0))
}
