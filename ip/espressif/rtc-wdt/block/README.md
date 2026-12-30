# Espressif's RTC watchdog (block)

`oer-ip-espressif-rtc-wdt-block`: the watchdog that counts the RTC slow clock and resets as much as the whole chip, and
the super watchdog beside it. The unit names no chip: it stands on `portable/` alone, and its registers come from its own
facts. Its name is the vendor's, of the header `rtc_wdt_reg.h`; the headers of the ESP32-P4, C5, C6 and C61 call the same
block `lp_wdt`, with 34 of its 35 fields where they are here.

| File | Holds |
|---|---|
| `../facts/type.toml` | the register model's type `RTC_WDT` |
| `../facts/unit.toml` | the clock and the reset it asks for, its divisions and the words no division holds |
| `../facts/sources.toml` | what they cite |
| `build.rs` | renders `registers` from them by `oer-build-registers-shape` |
| `src/lib.rs` | `RtcWatchdog` and `ArmedRtcWatchdog`, the atoms of an arming, a feed and a disarming; `SuperWatchdog` |

## What a chip adds

- **Its instance**, a type with a base, the clock that it counts and its reset. On the ESP32-S31 no bit shuts that
  clock, and the rate is what the chip's selector of the slow clock gives.
- **The eFuse that doubles the first stage's hold.**
- **What an action resets**, for the domains are the chip's.
