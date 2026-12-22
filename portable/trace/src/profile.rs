//! Program-counter samples.
//!
//! A sampler interrupts a hart on a fixed schedule and reports, for each
//! scheduled tick, a [`PcSample`]: the tick's number from the window's
//! first, the interrupted program counter and the interrupted level; and,
//! where the platform records it, a [`ReturnSample`] of the same tick: the
//! interrupted return address register, which names the caller of a leaf
//! function such as a memory copy.

use crate::event::{Channel, Domain, Event, Kind};

/// One scheduled tick of a sampler: where the hart was when it fired.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PcSample {
    tick: u32,
    pc: u32,
    level: u8,
}

impl PcSample {
    /// The last tick a sample encodes: 2^24 - 1, some 70 minutes at
    /// 250 microseconds a tick.
    pub const MAX_TICK: u32 = 0x00ff_ffff;

    /// A sample of tick `tick`, interrupted program counter `pc` and the
    /// interrupted code's raw level `level`; `None` past [`Self::MAX_TICK`].
    pub const fn new(tick: u32, pc: u32, level: u8) -> Option<Self> {
        if tick > Self::MAX_TICK {
            return None;
        }
        Some(Self { tick, pc, level })
    }

    pub const fn tick(&self) -> u32 {
        self.tick
    }

    pub const fn pc(&self) -> u32 {
        self.pc
    }

    pub const fn level(&self) -> u8 {
        self.level
    }
}

impl Event for PcSample {
    const KIND: Kind = Kind::new(Domain::Platform, 43);
    /// The platform's profile channel.
    const CHANNEL: Channel = match Channel::new(Domain::Platform, 6) {
        Ok(channel) => channel,
        Err(_) => panic!("the profile channel is in the platform range"),
    };

    fn encode(&self) -> [u32; 2] {
        // `new` bounds the tick to the word's upper 24 bits.
        [self.pc, self.tick.wrapping_shl(8) | u32::from(self.level)]
    }

    fn decode([pc, mark]: [u32; 2]) -> Option<Self> {
        let level = oer_portable_bounded::bits::U8::<8>::field_u32::<0>(mark).get();
        Some(Self {
            tick: tick_of(mark),
            pc,
            level,
        })
    }
}

/// The interrupted return address register of one sampler tick, reported
/// right after the tick's [`PcSample`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReturnSample {
    tick: u32,
    ra: u32,
}

impl ReturnSample {
    /// The return address `ra` of tick `tick`; `None` past
    /// [`PcSample::MAX_TICK`].
    pub const fn new(tick: u32, ra: u32) -> Option<Self> {
        if tick > PcSample::MAX_TICK {
            return None;
        }
        Some(Self { tick, ra })
    }

    pub const fn tick(&self) -> u32 {
        self.tick
    }

    pub const fn ra(&self) -> u32 {
        self.ra
    }
}

impl Event for ReturnSample {
    const KIND: Kind = Kind::new(Domain::Platform, 44);
    /// The profile channel, as [`PcSample`].
    const CHANNEL: Channel = PcSample::CHANNEL;

    fn encode(&self) -> [u32; 2] {
        // `new` bounds the tick to the word's upper 24 bits; the low byte
        // stays zero.
        [self.ra, self.tick.wrapping_shl(8)]
    }

    fn decode([ra, mark]: [u32; 2]) -> Option<Self> {
        let low = oer_portable_bounded::bits::U8::<8>::field_u32::<0>(mark).get();
        (low == 0).then_some(Self {
            tick: tick_of(mark),
            ra,
        })
    }
}

/// The tick an encoded sample's second word holds.
const fn tick_of(mark: u32) -> u32 {
    mark.wrapping_shr(8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_round_trips_through_its_event_words() {
        let sample = PcSample::new(PcSample::MAX_TICK, u32::MAX, 0x7f).unwrap();
        assert_eq!(PcSample::decode(sample.encode()), Some(sample));
        assert_eq!(PcSample::new(PcSample::MAX_TICK + 1, 0, 0), None);
    }

    #[test]
    fn a_return_sample_round_trips_and_refuses_a_foreign_low_byte() {
        let ret = ReturnSample::new(PcSample::MAX_TICK, u32::MAX).unwrap();
        assert_eq!(ReturnSample::decode(ret.encode()), Some(ret));
        assert_eq!(ReturnSample::new(PcSample::MAX_TICK + 1, 0), None);
        assert_eq!(ReturnSample::decode([4, 0x0000_0105]), None);
        assert_eq!(ReturnSample::CHANNEL, PcSample::CHANNEL);
        assert_ne!(ReturnSample::KIND, PcSample::KIND);
    }
}
