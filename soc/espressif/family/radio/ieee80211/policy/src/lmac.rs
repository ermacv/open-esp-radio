//! The Espressif LMAC's retry limits, lifetimes and default contention.
//!
//! The values are those `libpp[lmac.o]::lmacInit` installs in the pinned
//! ESP32-S31 library. They parameterize the portable algorithms of
//! `oer-protocols-ieee80211-core-upper-mac`, which a backend running the Espressif policy
//! instantiates with them.

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsLengthThreshold;
use oer_protocols_ieee80211_core_upper_mac::{AckFailureAccounting, AmpduRetryPolicy, RetryLimits};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

/// Short retry limit: `lmacConfMib[0x15]` of `lmacInit`.
pub const SHORT_RETRY_LIMIT: u8 = 0x20;
/// Long retry limit: `lmacConfMib[0x14]` of `lmacInit`.
pub const LONG_RETRY_LIMIT: u8 = 0x20;
/// dot11RTSThreshold in PSDU octets: `lmacInit` stores 0x092a at
/// `lmacConfMib+0x16`, and `lmacIsLongFrame` requests RTS for a longer
/// individual PSDU.
pub const RTS_THRESHOLD: RtsLengthThreshold = RtsLengthThreshold::new(0x092a);

/// The LMAC's retry counting.
///
/// SOURCE(esp32s31): `libpp[lmac.o]::lmacProcessAckTimeout`. Only a frame inside a
/// granted TXOP (descriptor word-0 bit 8) reaches `libpp[lmac.o]::lmacProcessLongRetryFail`;
/// every other frame, whatever its length, reaches
/// `libpp[lmac.o]::lmacProcessShortRetryFail(context, 0, 0, _)`, which counts the MPDU and
/// short retries against the short limit. A policy that requests no TXOP
/// therefore counts every ACK timeout as short.
pub const RETRY_LIMITS: RetryLimits = RetryLimits {
    short: SHORT_RETRY_LIMIT,
    long: LONG_RETRY_LIMIT,
    ack_failure: AckFailureAccounting::Short,
};

/// Lifetime of an A-MPDU member MSDU: 1536 lifetime units
/// of 1024 µs.
///
/// SOURCE(esp32s31): `libpp[lmac.o]::lmacMSDUAged` compares the time since the
/// MSDU's enqueue timestamp with the `lmacConfMib` lifetime that `lmacInit`
/// installs, 1536 units for an aggregate member (descriptor bit 22) and 1024
/// for an ordinary MPDU, each unit `<< 10` microseconds; executed in an
/// A-MPDU-resort comparison with the vendor library.
pub const AMPDU_MSDU_LIFETIME: Duration = Duration::from_micros(1536 << 10);

/// An MSDU with less than one lifetime unit left is aged.
///
/// SOURCE(esp32s31): `libpp[lmac.o]::lmacMSDUAged`, as for
/// [`AMPDU_MSDU_LIFETIME`].
pub const MSDU_AGED_MARGIN: Duration = Duration::from_micros(1 << 10);

/// The A-MPDU retry policy of the LMAC with a caller-chosen lifetime.
///
/// SOURCE(esp32s31): `libpp[pp.o]::ppResortTxAMPDU` keeps a partial BlockAck's
/// missing MPDUs in the aggregate without counting publications; only their
/// MSDU lifetime bounds those retries. `libpp[lmac.o]::lmacProcessAckTimeout`
/// enters `libpp[lmac.o]::lmacProcessShortRetryFail`/`libpp[lmac.o]::lmacProcessLongRetryFail`, which
/// republish an aggregate without any BlockAck until the `lmacConfMib` retry
/// limit; executed, both descriptor lengths end on the 32nd timeout through
/// `libpp[lmac.o]::lmacEndFrameExchangeSequence` (executed). The `libpp[trc.o]::rcReachRetryLimit`
/// cap of 11 attempts applies only while ESP-WIFI-MESH runs
/// (`g_mesh_is_started`). `libpp[lmac.o]::lmacProcessCtsTimeout` counts a failed protection
/// exchange against the same short limit, and `libpp[lmac.o]::lmacEndRetryAMPDUFail` then
/// keeps the aggregate and sends a BlockAckReq (executed).
/// What a missed single-MPDU aggregate does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SingleMpdu {
    /// It stays an aggregate behind a BlockAckReq.
    Retain,
    /// It leaves the aggregate.
    Unaggregate,
}

pub const fn ampdu_retry_policy(lifetime: Duration, single: SingleMpdu) -> AmpduRetryPolicy {
    let retain_single_mpdu = matches!(single, SingleMpdu::Retain);
    AmpduRetryPolicy {
        lifetime,
        aged_margin: MSDU_AGED_MARGIN,
        retry_limit: SHORT_RETRY_LIMIT,
        retain_single_mpdu,
    }
}

/// Initial AIFS and contention exponents supplied by the family policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DefaultContention {
    /// AIFS in slot units after SIFS.
    pub aifsn: U8<4>,
    /// Minimum contention exponent.
    pub ecw_min: U8<4>,
    /// Maximum contention exponent.
    pub ecw_max: U8<4>,
}
/// The contention an access category starts with before a BSS advertises
/// EDCA parameters.
///
/// SOURCE(esp32s31): complete `libpp[lmac.o]::lmacInit` and `lmacInitAc`. The five
/// arguments are queue, AIFSN, ECWmin, ECWmax, and TXOP. Ordinary queues
/// are VO=(2,2,3), VI=(2,3,4), BE=(3,4,10), and BK=(7,4,10).
pub const fn default_contention(access_category: WmmAccessCategory) -> DefaultContention {
    match access_category {
        WmmAccessCategory::Voice => DefaultContention {
            aifsn: U8::constant::<2>(),
            ecw_min: U8::constant::<2>(),
            ecw_max: U8::constant::<3>(),
        },
        WmmAccessCategory::Video => DefaultContention {
            aifsn: U8::constant::<2>(),
            ecw_min: U8::constant::<3>(),
            ecw_max: U8::constant::<4>(),
        },
        WmmAccessCategory::BestEffort => DefaultContention {
            aifsn: U8::constant::<3>(),
            ecw_min: U8::constant::<4>(),
            ecw_max: U8::constant::<10>(),
        },
        WmmAccessCategory::Background => DefaultContention {
            aifsn: U8::constant::<7>(),
            ecw_min: U8::constant::<4>(),
            ecw_max: U8::constant::<10>(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_indexed_by_aci() {
        assert_eq!(
            default_contention(WmmAccessCategory::Background),
            DefaultContention {
                aifsn: U8::constant::<7>(),
                ecw_min: U8::constant::<4>(),
                ecw_max: U8::constant::<10>()
            }
        );
        let policy = ampdu_retry_policy(AMPDU_MSDU_LIFETIME, SingleMpdu::Unaggregate);
        assert_eq!(policy.retry_limit, 32);
        assert_eq!(policy.aged_margin, Duration::from_micros(1024));
    }
}
