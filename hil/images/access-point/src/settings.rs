//! The numbers of this application: on which channel its network is, how it treats its clients and what it does when the radio
//! fails. None is tuned.

#[cfg(target_arch = "riscv32")]
pub mod start;

use core::num::{NonZeroU8, NonZeroU16};

use oer::access_point::{
    ApPolicy, ApPolicyValues, Attempts, BeaconInterval, BlockAckWindow, Channel, ChannelWidth,
    ClientAgreements, Country, DtimPeriod, GroupRenewal, GroupWindow, Idleness, RadioPolicy,
    RadioPolicyValues, RegulatoryDomain, RetryPolicy, RetryPolicyValues, SaQueryNumbers, SaePolicy,
    SaeTokenPeriod, TimeUnits, TxBlockAckPolicy, TxBlockAckPolicyValues, TxBlockAckRetry,
};
use oer::time::{Duration, NonZeroDuration};
use oer_portable_values_bounded::Index;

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

/// The network's channel: the stand's.
pub const CHANNEL: Channel = match Channel::ghz2_4(13, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("2.4 GHz has no such channel"),
};

/// How often a beacon goes.
pub const BEACONS: BeaconInterval = match BeaconInterval::new(TimeUnits::new(100)) {
    Some(interval) => interval,
    None => panic!("it is some time"),
};
/// Every second beacon announces what goes to everybody.
pub const DTIM: DtimPeriod = match DtimPeriod::new(2) {
    Some(period) => period,
    None => panic!("a period is one at least"),
};

/// A network that does not come up three times is told. The host asks again.
pub static RETRY: RetryPolicy = match RetryPolicy::new(RetryPolicyValues {
    attempts: Attempts::AtMost(NonZeroU16::new(3).unwrap()),
    first: NonZeroDuration::constant::<1_000_000>(),
    longest: Duration::from_secs(4),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("the longest pause is the first at least"),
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

/// How long the group's keys go at the most: a day, as `hostapd` by default, and ten seconds for the cases of the group's next key.
const GROUP_KEY_LASTS: NonZeroDuration = if cfg!(feature = "short-group-keys") {
    NonZeroDuration::constant::<10_000_000>()
} else {
    NonZeroDuration::constant::<86_400_000_000>()
};

/// The vendor's numbers where it has one (`protocols/ieee80211/core/roles/ap/README.md`).
pub const CLIENTS: ApPolicy = match ApPolicy::new(ApPolicyValues {
    association: NonZeroDuration::constant::<15_000_000>(),
    handshake_first: NonZeroDuration::constant::<100_000>(),
    handshake_later: NonZeroDuration::constant::<1_000_000>(),
    handshake_repeats: Index::constant::<3>(),
    inactivity: NonZeroDuration::constant::<300_000_000>(),
    sleep: NonZeroDuration::constant::<3_000_000>(),
    frame: NonZeroDuration::constant::<500_000>(),
    answer: NonZeroDuration::constant::<20_000>(),
    group_window: GroupWindow::new(NonZeroU8::new(4).unwrap()),
    sae: SaePolicy {
        open: 2,
        kept: NonZeroDuration::constant::<15_000_000>(),
        token_period: SaeTokenPeriod::new(NonZeroDuration::constant::<60_000_000>()),
    },
    sa_query: SaQueryNumbers {
        retry: NonZeroDuration::constant::<200_000>(),
        timeout: NonZeroDuration::constant::<1_024_000>(),
    },
    stranger: NonZeroDuration::constant::<1_000_000>(),
    group_renewal: GroupRenewal {
        behind_a_leave: NonZeroDuration::constant::<500_000>(),
        every: GROUP_KEY_LASTS,
    },
    agreements: ClientAgreements::By(&BLOCK_ACK),
}) {
    Ok(policy) => policy,
    Err(_) => panic!("a client that sleeps is not given up"),
};
