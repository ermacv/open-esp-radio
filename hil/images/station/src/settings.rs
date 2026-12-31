//! The numbers of this application: which channels it scans, how it seeks a network and what it does when it
//! fails. None is tuned.

#[cfg(target_arch = "riscv32")]
pub mod start;

use core::num::{NonZeroU8, NonZeroU16};

use oer::station::{
    Attempts, BlockAckWindow, Channel, ChannelWidth, ComebackTime, Country, Idleness, RadioPolicy,
    RadioPolicyValues, RegulatoryDomain, RetryPolicy, RetryPolicyValues, SaQueryNumbers,
    StaAssociationPolicy, StaLinkPolicy, StaPolicy, StaSaePolicy, StationPolicy, TxBlockAckPolicy,
    TxBlockAckPolicyValues, TxBlockAckRetry, UnmetHe,
};
use oer::time::{Duration, NonZeroDuration};

/// The rules of the country that the board is in.
pub const DOMAIN: RegulatoryDomain = {
    let Ok(country) = Country::new(*b"DE") else {
        panic!("two letters are a country");
    };
    match RegulatoryDomain::of(country) {
        Some(domain) => domain,
        None => panic!("the country's rules are not known"),
    }
};

/// Channel `NUMBER` of 2.4 GHz, 20 MHz wide.
const fn channel<const NUMBER: u8>() -> Channel {
    const {
        match Channel::ghz2_4(NUMBER, ChannelWidth::Mhz20) {
            Ok(channel) => channel,
            Err(_) => panic!("2.4 GHz has no such channel"),
        }
    }
}

/// Those that the scan visits.
pub const CHANNELS: [Channel; 13] = [
    channel::<1>(),
    channel::<6>(),
    channel::<11>(),
    channel::<2>(),
    channel::<3>(),
    channel::<4>(),
    channel::<5>(),
    channel::<7>(),
    channel::<8>(),
    channel::<9>(),
    channel::<10>(),
    channel::<12>(),
    channel::<13>(),
];

/// Channel `NUMBER` of 2.4 GHz, 40 MHz wide with the second channel above.
const fn above<const NUMBER: u8>() -> Channel {
    const {
        match Channel::ghz2_4(NUMBER, ChannelWidth::Mhz40Above) {
            Ok(channel) => channel,
            Err(_) => panic!("2.4 GHz has no such channel"),
        }
    }
}

/// Channel `NUMBER` of 2.4 GHz, 40 MHz wide with the second channel below.
const fn below<const NUMBER: u8>() -> Channel {
    const {
        match Channel::ghz2_4(NUMBER, ChannelWidth::Mhz40Below) {
            Ok(channel) => channel,
            Err(_) => panic!("2.4 GHz has no such channel"),
        }
    }
}

/// Every channel of 40 MHz that the country has in 2.4 GHz: the primary, and the second above or below.
pub const WIDE: [Channel; 18] = [
    above::<1>(),
    above::<2>(),
    above::<3>(),
    above::<4>(),
    above::<5>(),
    above::<6>(),
    above::<7>(),
    above::<8>(),
    above::<9>(),
    below::<5>(),
    below::<6>(),
    below::<7>(),
    below::<8>(),
    below::<9>(),
    below::<10>(),
    below::<11>(),
    below::<12>(),
    below::<13>(),
];

/// A connect that comes to nothing three times is told. The host asks again.
static RETRY: RetryPolicy = match RetryPolicy::new(RetryPolicyValues {
    attempts: Attempts::AtMost(NonZeroU16::new(3).unwrap()),
    first: NonZeroDuration::constant::<1_000_000>(),
    longest: Duration::from_secs(4),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the longest pause is the first at least"),
};
pub const STATION: StationPolicy = StationPolicy {
    retry: &RETRY,
    behind_a_link: Duration::from_millis(100),
};

/// A radio that fails five times in a row is off until the next Connect.
pub static FAILING: RadioPolicy = match RadioPolicy::new(RadioPolicyValues {
    most: NonZeroU8::new(5).unwrap(),
    pause: Duration::from_millis(100),
    down_from: NonZeroU8::new(2).unwrap(),
    quiet: NonZeroDuration::constant::<60_000_000>(),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("it is taken down before the last failure or behind it"),
};

pub static BLOCK_ACK: TxBlockAckPolicy = match TxBlockAckPolicy::new(TxBlockAckPolicyValues {
    window: BlockAckWindow::constant::<32>(),
    negotiation_timeout: NonZeroDuration::constant::<100_000>(),
    retry: TxBlockAckRetry {
        attempts: NonZeroU8::new(3).unwrap(),
        interval: Duration::from_secs(1),
    },
    idle: Idleness::Never,
    member_attempts: NonZeroU8::new(7).unwrap(),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the window is what one BlockAck answers for"),
};

pub const JOINS: StaPolicy = StaPolicy {
    authentication: NonZeroDuration::constant::<500_000>(),
    authentications: NonZeroU8::new(3).unwrap(),
    association: StaAssociationPolicy {
        answer: NonZeroDuration::constant::<1_000_000>(),
        retry: NonZeroDuration::constant::<200_000>(),
        comeback: ComebackTime::new(5_000),
        comeback_margin: ComebackTime::new(100),
    },
    sae: StaSaePolicy {
        commit: NonZeroDuration::constant::<4_000_000>(),
        confirm: NonZeroDuration::constant::<2_000_000>(),
    },
    message1: NonZeroDuration::constant::<3_000_000>(),
    message3: NonZeroDuration::constant::<6_000_000>(),
    sa_query: SaQueryNumbers {
        retry: NonZeroDuration::constant::<200_000>(),
        timeout: NonZeroDuration::constant::<1_024_000>(),
    },
    frame: NonZeroDuration::constant::<5_000_000>(),
    link: StaLinkPolicy {
        silence: NonZeroDuration::constant::<6_000_000>(),
        answered: NonZeroDuration::constant::<3_000_000>(),
        probe: NonZeroDuration::constant::<500_000>(),
        probes: NonZeroU8::new(5).unwrap(),
        directed: 3,
    },
    unmet_he: UnmetHe::Disregarded,
};
