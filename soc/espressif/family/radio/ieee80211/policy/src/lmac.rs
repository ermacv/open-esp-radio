//! The Espressif LMAC's lifetime of an aggregate's MSDU, which an image gives, as
//! `libpp[lmac.o]::lmacInit` installs it in the pinned ESP32-S31 library.

use oer_portable_time_values::Duration;

/// Lifetime of an A-MPDU member MSDU: 1536 lifetime units
/// of 1024 µs.
///
/// SOURCE(esp32s31): `libpp[lmac.o]::lmacMSDUAged` compares the time since the
/// MSDU's enqueue timestamp with the `lmacConfMib` lifetime that `lmacInit`
/// installs, 1536 units for an aggregate member (descriptor bit 22) and 1024
/// for an ordinary MPDU, each unit `<< 10` microseconds; executed in an
/// A-MPDU-resort comparison with the vendor library.
pub const AMPDU_MSDU_LIFETIME: Duration = Duration::from_micros(1536 << 10);
