//! How long the Espressif stack's station waits for a silent access point.
//!
//! SOURCE(esp32s31): complete `libnet80211[wl_cnx.o]::cnx_beacon_timeout_process`,
//! `libnet80211[wl_cnx.o]::send_ap_probe` and
//! `libnet80211[wl_cnx.o]::mgd_probe_send_timeout_process`. The silence behind which the first of
//! them runs is the interface's inactive time, 6 s by default (ESP-IDF
//! 4d80c1b29aeabc8e735ffc6e1be9bb23e95d1d5d `components/esp_wifi/include/esp_wifi.h`,
//! the inactive time of a station). Each probe names the network and waits 0x1f4 ms. With a count of
//! them of two or less the next goes to the access point, else to the broadcast address; with one of
//! four or less it goes, else the station leaves by its reason 200. A beacon or a Probe Response of
//! the access point sets the count to zero (`libnet80211[ieee80211_sta.o]::sta_recv_mgmt` +0x65e to
//! +0x698), and the timer that finds it so waits half of the inactive time.

use core::num::NonZeroU8;

use oer_portable_time_values::Duration;

/// The silence behind which the station asks for its access point.
pub const SILENCE: Duration = Duration::from_secs(6);

/// The same once a probe was answered.
pub const SILENCE_ONCE_ANSWERED: Duration = Duration::from_secs(3);

/// How long a probe waits for its answer.
pub const PROBE_INTERVAL: Duration = Duration::from_millis(500);

/// The probes that go before the station leaves.
pub const PROBES: NonZeroU8 = NonZeroU8::new(5).unwrap();

/// Those of them, from the first on, that go to the access point alone.
pub const DIRECTED_PROBES: u8 = 3;
