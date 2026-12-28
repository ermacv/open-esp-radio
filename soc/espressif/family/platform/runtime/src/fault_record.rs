//! The record of a fault, as retained memory holds it: one numeric envelope for every kind of
//! end. Its cell and the election of who writes it are `retained_fault`'s.
//! No old-layout decoder is provided. Integrity detects damaged bytes; it does
//! not guarantee retention or an atomic commit across a loss of power.
//!
//! A record is written where it lies ([`Record::write_in`]): its 192 octets never stand on
//! the stack of the path that fails, and its size is checked as the program is built. What
//! is read after it, a **supplement** ([`Whole::supplement`]), lies in the octets of the
//! same payload past the committed ones, with a mark and a sum of its own: a path that ends
//! while it is written leaves the record whole and the supplement absent.

use core::ops::DerefMut;

use oer_portable_values_bounded::Length;

/// The octets of observation one record holds: an exception's words and beside them what the
/// chip reads after it, the largest of all. A panic's takes 140. Whatever is larger does not
/// build.
pub const PAYLOAD_BYTES: usize = 152;
type PayloadLength = Length<PAYLOAD_BYTES>;
pub const VERSION: u32 = 4;
const COMPLETE: u32 = u32::from_le_bytes(*b"OERF");
/// The mark of a whole supplement.
const SUPPLEMENT: u32 = u32::from_le_bytes(*b"OERS");
/// A supplement's own words, before its octets: the mark, their count and their sum.
const SUPPLEMENT_WORDS: usize = 3;

/// What kind of end a record is of. A number that named a class once (5, 6) names no other: an
/// older image's record may hold it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Class {
    HardwareImpossible = 1,
    UnexpectedHardware = 2,
    SoftwareInvariant = 3,
    ConfigurationBoot = 4,
    CpuException = 7,
    RequestedReset = 8,
    RustPanic = 9,
}

impl Class {
    pub const fn from_code(code: u32) -> Result<Self, Error> {
        Ok(match code {
            1 => Self::HardwareImpossible,
            2 => Self::UnexpectedHardware,
            3 => Self::SoftwareInvariant,
            4 => Self::ConfigurationBoot,
            7 => Self::CpuException,
            8 => Self::RequestedReset,
            9 => Self::RustPanic,
            _ => return Err(Error::UnknownClass(code)),
        })
    }
}

/// Who a record is of; a reason's number is its domain's own. A number that named a domain once
/// (4, 5, 9 to 11, 14) names no other: an older image's record may hold it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Domain {
    Runtime = 1,
    Panic = 2,
    InvalidHart = 3,
    CpuException = 12,
    /// A start that refused, by its reason.
    Boot = 13,
    /// A running program that ended by a fault of its own, by its reason.
    Program = 15,
    /// A program that restarted the chip by its own word.
    Restart = 16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Incomplete,
    UnknownVersion(u32),
    UnknownClass(u32),
    Overflow { length: usize },
    Corrupt,
    Payload,
    Domain,
}

/// The number by which a hart names itself (`mhartid`). A path that fails may read one that no
/// hart of the chip has, and records it as it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HartId(u32);

impl HartId {
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// The running hart's.
    #[cfg(target_arch = "riscv32")]
    pub fn running() -> Self {
        Self(oer_portable_machine_riscv::hart_id() as u32)
    }

    pub const fn get(self) -> u32 {
        self.0
    }

    /// In one octet, for who has no room for more: 255 for every number past it, which no hart of
    /// a chip has.
    pub fn octet(self) -> u8 {
        u8::try_from(self.0).unwrap_or(u8::MAX)
    }
}

/// What a record says of itself, before what it observed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Head {
    pub class: Class,
    pub domain: Domain,
    /// Its number in the domain.
    pub reason: u32,
    pub hart: HartId,
    pub context: u32,
    /// The number of the start it is made in; zero where none is known. A boot that finds
    /// it tells by the number whether it is of the start just before, or of an older one
    /// whose record was never printed whole.
    pub start: u32,
}

/// Every bit pattern is valid Rust data. Only `peek` validates a diagnostic.
#[derive(Clone, Copy, Debug, Eq, PartialEq, bytemuck::AnyBitPattern)]
#[repr(C)]
pub struct Record {
    complete: u32,
    version: u32,
    length: u32,
    class: u32,
    domain: u32,
    reason: u32,
    hart: u32,
    context: u32,
    /// The number of the start it was made in; zero where none was known.
    made_in: u32,
    payload: [u8; PAYLOAD_BYTES],
    checksum: u32,
}

const _: () = const {
    if core::mem::size_of::<Record>() != 192 {
        panic!("fault envelope layout must match version four");
    }
};

impl Record {
    pub const EMPTY: Self = Self {
        complete: 0,
        version: VERSION,
        length: 0,
        class: 0,
        domain: 0,
        reason: 0,
        hart: 0,
        context: 0,
        made_in: 0,
        payload: [0; PAYLOAD_BYTES],
        checksum: 0,
    };

    /// Write a record of one `T` in place, which `lay` fills from zero: its size is checked as
    /// the program is built, and nothing of it is left out. The mark goes first and comes
    /// last, after every octet and their sum.
    #[optimize(size)]
    pub fn write_in<T: bytemuck::Pod>(&mut self, head: Head, lay: impl FnOnce(&mut T)) {
        let length = const {
            match PayloadLength::new(size_of::<T>()) {
                Ok(length) => length,
                Err(_) => panic!("a record fits the shared envelope"),
            }
        };
        const {
            if !core::mem::offset_of!(Self, payload).is_multiple_of(align_of::<T>())
                || align_of::<T>() > align_of::<Self>()
            {
                panic!("a record's payload lies on its value's alignment");
            }
        }
        self.fill(head, length, |payload| {
            // The checks above are that its octets are there and aligned.
            if let Some(value) = payload
                .get_mut(..size_of::<T>())
                .and_then(|octets| bytemuck::try_from_bytes_mut(octets).ok())
            {
                lay(value);
            }
        });
    }

    /// Write a record of `text` in place.
    #[optimize(size)]
    pub fn write_text<const BYTES: usize>(&mut self, head: Head, text: crate::Name<BYTES>) {
        const {
            if BYTES > PAYLOAD_BYTES {
                panic!("a record fits the shared envelope");
            }
        }
        let text = text.as_str().as_bytes();
        self.fill(head, Length::clamped(text.len()), |payload| {
            put(payload, text)
        });
    }

    /// Write a record of the `length` octets that `lay` lays over zeros.
    #[optimize(size)]
    fn fill(
        &mut self,
        head: Head,
        length: PayloadLength,
        lay: impl FnOnce(&mut [u8; PAYLOAD_BYTES]),
    ) {
        self.complete = 0;
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        self.version = VERSION;
        self.length = length.get() as u32;
        self.class = head.class as u32;
        self.domain = head.domain as u32;
        self.reason = head.reason;
        self.hart = head.hart.get();
        self.context = head.context;
        self.made_in = head.start;
        // The octets past the record's are zero, so no earlier supplement is this record's.
        self.payload = [0; PAYLOAD_BYTES];
        lay(&mut self.payload);
        self.checksum = self.sum();
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        self.complete = COMPLETE;
    }

    /// The sum of the envelope and of the octets it counts.
    #[optimize(size)]
    fn sum(&self) -> u32 {
        let length = usize::try_from(self.length).unwrap_or(PAYLOAD_BYTES);
        let head = [
            self.version,
            self.length,
            self.class,
            self.domain,
            self.reason,
            self.hart,
            self.context,
            self.made_in,
        ]
        .iter()
        .fold(SUM, |sum, word| fold(sum, &word.to_le_bytes()));
        fold(head, self.payload.get(..length).unwrap_or(&self.payload))
    }

    pub fn peek(&self) -> Result<View<'_>, Error> {
        if self.complete != COMPLETE {
            return Err(Error::Incomplete);
        }
        if self.version != VERSION {
            return Err(Error::UnknownVersion(self.version));
        }
        let length = usize::try_from(self.length).map_err(|_| Error::Payload)?;
        let length = PayloadLength::new(length).map_err(|_| Error::Overflow { length })?;
        let payload = length.prefix(&self.payload);
        let class = Class::from_code(self.class)?;
        if self.checksum != self.sum() {
            return Err(Error::Corrupt);
        }
        Ok(View {
            class,
            domain: self.domain,
            reason: self.reason,
            hart: HartId::new(self.hart),
            context: self.context,
            start: self.made_in,
            payload,
            supplement: self
                .payload
                .get(beside(length).get()..)
                .and_then(supplement_of),
        })
    }

    /// Whether no record was written here, or the last one was said.
    pub const fn is_empty(&self) -> bool {
        self.complete != COMPLETE
    }

    /// The emitter's `Ok` acknowledges the complete output. Refusal keeps bytes.
    pub fn report<E>(
        &mut self,
        emit: impl FnOnce(View<'_>) -> Result<(), E>,
    ) -> Result<(), ReportError<E>> {
        emit(self.peek().map_err(ReportError::Record)?).map_err(ReportError::Output)?;
        self.complete = 0;
        Ok(())
    }
}

/// A record of `WORDS` words, written whole where `R` holds it, and the place beside it.
#[must_use = "a place let go may be written over"]
pub struct Whole<R, const WORDS: usize> {
    record: R,
}

impl<R: DerefMut<Target = Record>, const WORDS: usize> Whole<R, WORDS> {
    /// Write a record of `words` into `record`, as [`Record::write_in`].
    #[optimize(size)]
    pub fn write(mut record: R, head: Head, words: &[u32; WORDS]) -> Self {
        let length = const {
            match PayloadLength::new(size_of::<[u32; WORDS]>()) {
                Ok(length) => length,
                Err(_) => panic!("a record fits the shared envelope"),
            }
        };
        record.fill(head, length, |payload| {
            put(payload, bytemuck::cast_slice(words));
        });
        Self { record }
    }

    /// Write what was read after the record beside it: its mark last, and nothing of the
    /// record touched. That it fits there is checked as the program is built.
    #[optimize(size)]
    pub fn supplement<T: bytemuck::NoUninit>(&mut self, read: &T) {
        const {
            if size_of::<[u32; WORDS]>() + SUPPLEMENT_WORDS * 4 + size_of::<T>() > PAYLOAD_BYTES {
                panic!("a supplement fits beside its record");
            }
        }
        let read = bytemuck::bytes_of(read);
        // The check above is that both parts of the payload are there.
        let Some((own, octets)) = self
            .record
            .payload
            .get_mut(size_of::<[u32; WORDS]>()..)
            .and_then(|rest| rest.split_first_chunk_mut::<{ SUPPLEMENT_WORDS * 4 }>())
        else {
            return;
        };
        *own = [0; SUPPLEMENT_WORDS * 4];
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        octets.fill(0);
        put(octets, read);
        let counted = [0, read.len() as u32, fold(SUM, read)];
        put(own, bytemuck::cast_slice(&counted));
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        if let Some(mark) = own.first_chunk_mut() {
            *mark = SUPPLEMENT.to_le_bytes();
        }
    }
}

/// The first value of a sum (FNV-1a, 32 bits).
pub(crate) const SUM: u32 = 0x811c_9dc5;

/// `sum` over `octets` too.
#[optimize(size)]
pub(crate) fn fold(sum: u32, octets: &[u8]) -> u32 {
    octets.iter().fold(sum, |sum, octet| {
        (sum ^ u32::from(*octet)).wrapping_mul(0x0100_0193)
    })
}

/// Lay `from` at the beginning of `octets`: every caller's fits, by a check of its own as the
/// program is built.
#[optimize(size)]
fn put(octets: &mut [u8], from: &[u8]) {
    for (to, from) in octets.iter_mut().zip(from) {
        *to = *from;
    }
}

/// Where a supplement begins beside a record of `length` octets: at the next word, of which the
/// payload has whole ones.
const fn beside(length: PayloadLength) -> PayloadLength {
    PayloadLength::clamped(length.get().saturating_add(3) & !3)
}

/// The supplement in `rest`, if one was written whole.
fn supplement_of(rest: &[u8]) -> Option<&[u8]> {
    let (own, octets) = rest.split_first_chunk::<{ SUPPLEMENT_WORDS * 4 }>()?;
    let word = |octets: &[u8]| octets.first_chunk().copied().map(u32::from_le_bytes);
    if word(own)? != SUPPLEMENT {
        return None;
    }
    let count = word(own.get(4..)?)?;
    let sum = word(own.get(8..)?)?;
    let octets = octets.get(..usize::try_from(count).ok()?)?;
    (fold(SUM, octets) == sum).then_some(octets)
}

#[derive(Debug, Eq, PartialEq)]
pub enum ReportError<E> {
    Record(Error),
    Output(E),
}

#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pub class: Class,
    pub domain: u32,
    pub reason: u32,
    pub hart: HartId,
    pub context: u32,
    /// The number of the start it was made in; zero where none was known.
    pub start: u32,
    pub payload: &'a [u8],
    /// What was read after it; none where nothing was, or its path ended before.
    pub supplement: Option<&'a [u8]>,
}

impl View<'_> {
    pub fn decode<T: bytemuck::AnyBitPattern>(&self, domain: Domain) -> Result<T, Error> {
        if self.domain != domain as u32 {
            return Err(Error::Domain);
        }
        bytemuck::try_pod_read_unaligned(self.payload).map_err(|_| Error::Payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANIC: Head = Head {
        class: Class::RustPanic,
        domain: Domain::Panic,
        reason: 1,
        hart: HartId::new(0),
        context: 0,
        start: 0,
    };

    fn written<const OCTETS: usize>(head: Head, octets: [u8; OCTETS]) -> Record {
        let mut record = Record::EMPTY;
        record.write_in(head, |payload: &mut [u8; OCTETS]| *payload = octets);
        record
    }

    #[test]
    fn a_record_has_its_value_s_octets_over_zeros() {
        let mut record = written(PANIC, [7; PAYLOAD_BYTES]);
        record.write_in(PANIC, |words: &mut [u32; 2]| {
            assert_eq!(*words, [0; 2]);
            words[1] = 0x0403_0201;
        });
        assert_eq!(record.peek().unwrap().payload, &[0, 0, 0, 0, 1, 2, 3, 4]);
        assert!(record.payload[8..].iter().all(|octet| *octet == 0));
        record.write_text(PANIC, crate::name!("entropy"; 32));
        assert_eq!(record.peek().unwrap().payload, b"entropy");
    }

    #[test]
    fn a_damaged_or_unknown_record_is_not_reported() {
        let mut corrupt = written(PANIC, [7]);
        corrupt.version = u32::MAX;
        let emitted = core::cell::Cell::new(false);
        assert_eq!(
            corrupt.report(|_| {
                emitted.set(true);
                Ok::<_, ()>(())
            }),
            Err(ReportError::Record(Error::UnknownVersion(u32::MAX)))
        );
        assert!(!emitted.get());
    }

    #[test]
    fn reboot_peek_output_refusal_and_success() {
        let head = Head {
            class: Class::UnexpectedHardware,
            domain: Domain::Runtime,
            reason: 11,
            hart: HartId::new(u32::MAX),
            context: 3,
            start: 0,
        };
        let mut reboot = Record::EMPTY;
        reboot.write_in(head, |octets: &mut [u8; 44]| *octets = [0xff; 44]);
        let first = reboot;
        assert_eq!(reboot.peek().unwrap().payload, &[0xff; 44]);
        assert_eq!(reboot.report(|_| Err(7)), Err(ReportError::Output(7)));
        assert_eq!(reboot, first);
        reboot
            .report(|view| {
                assert_eq!(view.reason, 11);
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(reboot.peek().unwrap_err(), Error::Incomplete);
    }

    #[test]
    fn a_record_names_its_start_and_its_checksum_covers_the_number() {
        let mut kept = written(Head { start: 41, ..PANIC }, [7]);
        assert_eq!(kept.peek().unwrap().start, 41);
        kept.made_in = 42;
        assert_eq!(kept.peek().unwrap_err(), Error::Corrupt);
    }

    /// Whatever a path that ends in the middle of the supplement leaves, the record is
    /// whole, and the supplement is there only when all of it is.
    #[test]
    fn a_supplement_is_read_whole_or_not_at_all_and_never_touches_the_record() {
        let words = [0x0403_0201, 5];
        let mut whole = Record::EMPTY;
        let _ = Whole::write(&mut whole, PANIC, &words);
        let record = whole;
        let mut beside = Whole::write(&mut whole, PANIC, &words);
        beside.supplement(&[6_u8, 7, 8]);
        drop(beside);
        let payload = record.peek().unwrap().payload;
        assert_eq!(whole.peek().unwrap().payload, payload);
        assert_eq!(whole.peek().unwrap().supplement, Some(&[6, 7, 8][..]));
        for at in 8..8 + SUPPLEMENT_WORDS * 4 + 3 {
            if whole.payload[at] == record.payload[at] {
                continue;
            }
            let mut torn = whole;
            torn.payload[at] = record.payload[at];
            let view = torn.peek().unwrap();
            assert_eq!(view.payload, payload);
            assert_eq!(view.supplement, None, "octet {at}");
        }
        // The next record's path that ends before its supplement has none.
        let _ = Whole::write(&mut whole, PANIC, &words);
        assert_eq!(whole.peek().unwrap().supplement, None);
    }

    #[test]
    fn a_second_supplement_replaces_the_first_whole() {
        let mut record = Record::EMPTY;
        let mut beside = Whole::write(&mut record, PANIC, &[1]);
        beside.supplement(&[1_u8; 9]);
        beside.supplement(&[2_u8, 3]);
        drop(beside);
        assert_eq!(record.peek().unwrap().supplement, Some(&[2, 3][..]));
    }

    #[test]
    fn corruption_version_and_overflow_are_typed() {
        let valid = written(PANIC, [7]);
        let mut bad = valid;
        bad.payload[0] ^= 1;
        assert_eq!(bad.peek().unwrap_err(), Error::Corrupt);
        bad = valid;
        bad.version = u32::MAX;
        assert_eq!(bad.peek().unwrap_err(), Error::UnknownVersion(u32::MAX));
        bad = valid;
        bad.length = u32::MAX;
        assert!(matches!(bad.peek(), Err(Error::Overflow { .. })));
        bad = valid;
        bad.class = u32::MAX;
        assert_eq!(bad.peek().unwrap_err(), Error::UnknownClass(u32::MAX));
    }
}
