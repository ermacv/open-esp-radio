//! The evaluator's own memory: typed segments, each with its range and its
//! rights. What no segment holds is the bus's or nobody's.

use crate::Width;
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_portable_values_bounded::bits::{U8, U16};

/// What a segment holds and what may be done with it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Contents {
    /// Instructions: fetched and read, never written.
    Code(Vec<u8>),
    /// Constants: read, never fetched or written.
    ReadOnly(Vec<u8>),
    /// Data: read and written, never fetched.
    Data(Vec<u8>),
    /// An image's own memory, as the chip has it: fetched, read and written.
    Image(Vec<u8>),
    /// A stack: each byte is written before it is read, or reading it
    /// stops the run.
    Stack(Vec<Option<u8>>),
}

impl Contents {
    fn len(&self) -> usize {
        match self {
            Self::Code(bytes) | Self::ReadOnly(bytes) | Self::Data(bytes) | Self::Image(bytes) => {
                bytes.len()
            }
            Self::Stack(bytes) => bytes.len(),
        }
    }
}

/// One range of the memory with its contents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Segment {
    base: Address<Image>,
    contents: Contents,
}

impl Segment {
    /// `bytes` at `base`, as `contents` says.
    pub const fn new(base: Address<Image>, contents: Contents) -> Self {
        Self { base, contents }
    }

    /// A stack of `bytes` bytes at `base`, none written yet.
    pub fn stack(base: Address<Image>, bytes: Offset) -> Self {
        let length = usize::try_from(bytes.get()).unwrap_or(usize::MAX);
        Self::new(base, Contents::Stack(vec![None; length]))
    }

    /// Its first address.
    pub const fn base(&self) -> Address<Image> {
        self.base
    }

    /// Its contents.
    pub const fn contents(&self) -> &Contents {
        &self.contents
    }

    /// The offset of `address` in the segment, if the segment holds it.
    fn offset(&self, address: Address<Image>) -> Option<usize> {
        let offset = usize::try_from(address.checked_sub(self.base)?.get()).ok()?;
        (offset < self.contents.len()).then_some(offset)
    }

    /// One past its last address, in 64 bits: a segment may end at the top
    /// of the address space.
    fn end(&self) -> u64 {
        u64::from(self.base.get())
            .saturating_add(u64::try_from(self.contents.len()).unwrap_or(u64::MAX))
    }
}

/// Why segments do not make a memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    /// A segment of no bytes, at its base.
    Empty { base: Address<Image> },
    /// A segment that runs past the 32-bit address space, at its base.
    PastAddressSpace { base: Address<Image> },
    /// Two segments share an address: the bases of both.
    Overlap {
        first: Address<Image>,
        second: Address<Image>,
    },
}

/// Why an access to a held address could not be made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fault {
    /// The access runs past its segment's end at this address.
    Unmapped(Address<Image>),
    /// A fetch from a segment that is not code.
    NotCode,
    /// A store to code or to constants.
    ReadOnly,
    /// A read of a stack byte never written, at this address.
    Unwritten(Address<Image>),
}

/// The evaluator's memory: segments that share no address.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Memory {
    segments: Vec<Segment>,
}

impl Memory {
    /// The memory of `segments`, which must be non-empty, inside the
    /// address space and apart.
    ///
    /// # Errors
    ///
    /// The first segment that breaks the layout, as [`Layout`] names it.
    pub fn new(mut segments: Vec<Segment>) -> Result<Self, Layout> {
        segments.sort_by_key(Segment::base);
        for segment in &segments {
            if segment.contents.len() == 0 {
                return Err(Layout::Empty { base: segment.base });
            }
            if segment.end() > 1 << 32 {
                return Err(Layout::PastAddressSpace { base: segment.base });
            }
        }
        for pair in segments.windows(2) {
            if let [first, second] = pair
                && first.end() > u64::from(second.base.get())
            {
                return Err(Layout::Overlap {
                    first: first.base,
                    second: second.base,
                });
            }
        }
        Ok(Self { segments })
    }

    /// The memory with `octet` in every stack byte never written.
    #[must_use]
    pub fn with_unwritten(mut self, octet: u8) -> Self {
        for segment in &mut self.segments {
            if let Contents::Stack(bytes) = &mut segment.contents {
                for byte in bytes {
                    byte.get_or_insert(octet);
                }
            }
        }
        self
    }

    /// Whether a segment holds `address`.
    pub fn holds(&self, address: Address<Image>) -> bool {
        self.segment(address).is_some()
    }

    /// The `length` bytes from `address` as they stand: none where a byte
    /// is not held or is a stack byte never written.
    pub fn read(&self, address: Address<Image>, length: Offset) -> Option<Vec<u8>> {
        (0..length.get())
            .map(|index| {
                // The byte's address: the machine's word, refused past the
                // 32-bit space.
                let address = address.checked_add(Offset::new(index))?;
                let (segment, offset) = self.segment(address)?;
                match &segment.contents {
                    Contents::Code(bytes)
                    | Contents::ReadOnly(bytes)
                    | Contents::Data(bytes)
                    | Contents::Image(bytes) => bytes.get(offset).copied(),
                    Contents::Stack(bytes) => bytes.get(offset).copied().flatten(),
                }
            })
            .collect()
    }

    /// The segments, by base.
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// The place of the one segment that may hold `address`: the last that begins at it or before.
    fn at(&self, address: Address<Image>) -> Option<usize> {
        let behind = self.segments.partition_point(|of| of.base <= address);
        behind.checked_sub(1)
    }

    fn segment(&self, address: Address<Image>) -> Option<(&Segment, usize)> {
        let segment = self.segments.get(self.at(address)?)?;
        segment.offset(address).map(|offset| (segment, offset))
    }

    fn segment_mut(&mut self, address: Address<Image>) -> Option<(&mut Segment, usize)> {
        let at = self.at(address)?;
        let segment = self.segments.get_mut(at)?;
        segment.offset(address).map(|offset| (segment, offset))
    }

    /// The `width` bytes at `address`, little-endian, as a fetch takes
    /// them: none where no segment holds `address`.
    pub(crate) fn fetch(
        &self,
        address: Address<Image>,
        width: Width,
    ) -> Option<Result<u32, Fault>> {
        let (segment, offset) = self.segment(address)?;
        Some(match &segment.contents {
            Contents::Code(bytes) | Contents::Image(bytes) => gather(bytes, offset, width)
                .ok_or_else(|| Fault::Unmapped(first_past(segment, address))),
            Contents::ReadOnly(_) | Contents::Data(_) | Contents::Stack(_) => Err(Fault::NotCode),
        })
    }

    /// The `width` bytes at `address`, little-endian, zero-extended: none
    /// where no segment holds `address`.
    pub(crate) fn load(&self, address: Address<Image>, width: Width) -> Option<Result<u32, Fault>> {
        let (segment, offset) = self.segment(address)?;
        Some(match &segment.contents {
            Contents::Code(bytes)
            | Contents::ReadOnly(bytes)
            | Contents::Data(bytes)
            | Contents::Image(bytes) => gather(bytes, offset, width)
                .ok_or_else(|| Fault::Unmapped(first_past(segment, address))),
            Contents::Stack(bytes) => {
                let mut value = 0_u32;
                for index in 0..u32::from(width.bytes()) {
                    let at = Address::new(address.get().wrapping_add(index));
                    let byte = offset
                        .checked_add(usize::try_from(index).unwrap_or(usize::MAX))
                        .and_then(|offset| bytes.get(offset));
                    match byte {
                        Some(Some(byte)) => {
                            value |= u32::from(*byte) << index.wrapping_mul(8);
                        }
                        Some(None) => return Some(Err(Fault::Unwritten(at))),
                        None => return Some(Err(Fault::Unmapped(at))),
                    }
                }
                Ok(value)
            }
        })
    }

    /// Store the low `width` bytes of `value` at `address`, little-endian:
    /// none where no segment holds `address`.
    pub(crate) fn store(
        &mut self,
        address: Address<Image>,
        width: Width,
        value: u32,
    ) -> Option<Result<(), Fault>> {
        let (segment, offset) = self.segment_mut(address)?;
        let past = first_past(segment, address);
        let fits = offset
            .checked_add(usize::from(width.bytes()))
            .is_some_and(|end| end <= segment.contents.len());
        if !fits && !matches!(segment.contents, Contents::Code(_) | Contents::ReadOnly(_)) {
            return Some(Err(Fault::Unmapped(past)));
        }
        // The stored octets: the value's low `width` of them, each one
        // written.
        let (byte, half, word);
        let written: &[u8] = match width {
            Width::Byte => {
                byte = [U8::<8>::field_u32::<0>(value).get()];
                &byte
            }
            Width::Half => {
                half = U16::<16>::field_u32::<0>(value).get().to_le_bytes();
                &half
            }
            Width::Word => {
                word = value.to_le_bytes();
                &word
            }
        };
        Some(match &mut segment.contents {
            Contents::Code(_) | Contents::ReadOnly(_) => Err(Fault::ReadOnly),
            Contents::Data(memory) | Contents::Image(memory) => {
                for (place, byte) in memory.iter_mut().skip(offset).zip(written) {
                    *place = *byte;
                }
                Ok(())
            }
            Contents::Stack(memory) => {
                for (place, byte) in memory.iter_mut().skip(offset).zip(written) {
                    *place = Some(*byte);
                }
                Ok(())
            }
        })
    }
}

/// The `width` bytes of `bytes` from `offset`, little-endian; none if they
/// run past its end.
fn gather(bytes: &[u8], offset: usize, width: Width) -> Option<u32> {
    let length = usize::from(width.bytes());
    let slice = bytes.get(offset..offset.checked_add(length)?)?;
    Some(
        slice
            .iter()
            .rev()
            .fold(0_u32, |value, byte| (value << 8) | u32::from(*byte)),
    )
}

/// The first address past `segment`'s end, as an access from `address`
/// reaches it: the segment's end, which fits 32 bits when an access runs
/// past it.
fn first_past(segment: &Segment, address: Address<Image>) -> Address<Image> {
    u32::try_from(segment.end()).map_or(address, Address::new)
}
