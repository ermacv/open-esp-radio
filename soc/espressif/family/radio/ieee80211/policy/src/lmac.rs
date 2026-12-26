//! The Espressif LMAC's values that an image gives: the length from which a frame alone
//! goes behind RTS and CTS, and the lifetime of an aggregate's MSDU. They are those that
//! `libpp[lmac.o]::lmacInit` installs in the pinned ESP32-S31 library.

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsLengthThreshold;

/// dot11RTSThreshold in PSDU octets.
///
/// SOURCE(esp32s31): `libpp[lmac.o]::lmacInit` stores 0x092a at `lmacConfMib+0x16`, and
/// `libpp[lmac.o]::lmacIsLongFrame` compares a frame's length with it.
pub const RTS_THRESHOLD: RtsLengthThreshold = RtsLengthThreshold::new(0x092a);

/// Lifetime of an A-MPDU member MSDU: 1536 lifetime units
/// of 1024 µs.
///
/// SOURCE(esp32s31): `libpp[lmac.o]::lmacMSDUAged` compares the time since the
/// MSDU's enqueue timestamp with the `lmacConfMib` lifetime that `lmacInit`
/// installs, 1536 units for an aggregate member (descriptor bit 22) and 1024
/// for an ordinary MPDU, each unit `<< 10` microseconds; executed in an
/// A-MPDU-resort comparison with the vendor library.
pub const AMPDU_MSDU_LIFETIME: Duration = Duration::from_micros(1536 << 10);
