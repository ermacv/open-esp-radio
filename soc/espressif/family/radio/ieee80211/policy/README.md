# Espressif IEEE 802.11 transmit policy

`oer-soc-espressif-family-radio-ieee80211-policy` is the Espressif family's policy data for
the portable transmit algorithms above the
[lower-MAC port](../../../../../../protocols/ieee80211/contracts/lower-mac/README.md). The algorithms are
written once in [`oer-protocols-ieee80211-core-upper-mac`](../../../../../../protocols/ieee80211/core/upper-mac/README.md)
and `oer-protocols-ieee80211-wire`; they take limits, rate ladders and estimates as
parameters, and this package supplies the values the vendor stack uses. It
is a `family` package (`family = "espressif"`): chips of the family may
depend on it, and portable code never does.

| Module | Contents | Source |
| --- | --- | --- |
| `rate_schedule` | The nine rate-schedule arenas in their post-`rcAttach` state, the `rcGetRate` record walk, the `rcReachRetryLimit` publication budget and the `rcUpdatePhyMode` rate-to-record maps | `libpp.a[trc.o]` |
| `rate_control` | The per-association rate control over those schedules: schedule selection at association (`StaRateControlAssociation`, `rcUpdatePhyMode`), the ordinary schedule lowered under retry pressure (`rcTxUpdatePer`) and raised and lowered by its evaluation (`rcUpdateRate`), the independent A-MPDU schedule moved by BlockAck windows (`rcUpdateTxDoneAmpdu2`), the ACK-SNR filter and the profile of the peer's sounding reports; and `EspressifRateControl`, which is that behind the portable `RateControl`; values only; a BlockAck without an SNR sample leaves the ACK-SNR filter as it is, a reviewed difference from the vendor | `libpp.a[trc.o]`, its `rcGetRate` and `rcReachRetryLimit` for the retry plan, `libpp.a[if_hwctrl.o]::ic_set_trc`, `libnet80211.a[wl_cnx.o]::ic_set_sta` |
| `rate_record` | The opaque twelve-byte rate-schedule record (`RateScheduleRef`), its decoded values (`RateScheduleRecordState`), a record's place (`RecordIndex`) and a vendor's rate code (`RateCode`) | `libpp.a[trc.o]` |
| `rate_code` | `wifi_phy_rate_t` codes of the records as portable `PhyRate`s, by schedule | `esp_wifi_types_generic.h` |
| `retry_ladder` | The ordinary-MPDU retry ladder of legacy, HT and HE rates (`EspressifRetryLadder`, a portable `RateLadder`) | `libpp.a[trc.o]::{rcGetRate, rcUpdatePhyMode}` |
| `lmac` | Short and long retry limits (32), ACK-timeout accounting, the RTS threshold (2346 octets), the A-MPDU MSDU lifetime and aging margin, the A-MPDU retry policy and the default contention per access category (`DefaultContention`) | `libpp.a[lmac.o]::{lmacInit, lmacInitAc, lmacProcessAckTimeout, lmacMSDUAged}`, `libpp.a[pp.o]::ppResortTxAMPDU` |
| `he_txop` | The HE TXOP duration RTS byte budget (`EspressifHeTxopRtsBudget`, a portable `HeTxopRtsBudget`) | `libpp.a[if_hwctrl.o]::ic_set_he_rts_threshold_bytes_tab` |
| `ccmp` | The CCMP transmit packet-number step of three | `libnet80211.a[ieee80211_crypto_ccmp.o]::ccmp_encap` |
| `classification` | The TX classifier's finite decisions: which protocols take a fixed per-packet rate, the user priority of a protocol word and the WMM admission downgrade | pinned `libnet80211.a[ieee80211_output.o]` |
| `connection_coex` | The coexistence events (45, 46) and priorities a reconnecting station's Probe Request, Authentication, Association and EAPOL frames request, and the `ConnectionFrameCoex` port a chip implements | `libpp.a[pp.o]::pp_coex_tx_request`, `libpp.a[pm_coex.o]::pm_coex_reconnect_policy` |

The values were recovered from the ESP32-S31 libraries pinned in
`soc/espressif/esp32s31/vendor/artifacts.toml`; each item's `SOURCE` comment names
the vendor function it was read from. A chip of the family whose pinned
libraries differ needs its own reviewed values before it uses them.

The schedule walk, the retry ladder and the adaptive rate control (`trc`),
which chooses a frame's first rate, live here, not in the portable package,
because they are inseparable from the vendor schedule bytes.

## A controller of each peer

`EspressifRateControl<K>` is one linked peer's portable `RateControl` on a port of the
capabilities `K`: made in its place with the link and ended with it. It answers for the network's
data alone. A management frame, an EAPOL frame and a group's go by the standard's rule
(`management::management_rate`), as they do for every policy, so the vendor's record for them
(`rcGetSched`'s) is not here.

- **The plan of a frame sent alone** is the vendor's: the current record's rate, then down the
  retry ladder of that rate, by the record's four counts of attempts. That every record has
  four counts above zero, which make its whole budget, is checked at the build, so a plan has
  always its place and is never refused.
- **The width is asked with**, and the record does not hold it: a rate goes at the width that may go
  now, never wider than the link, with the guard interval that the peer takes at that width.
- **Both walks are in every controller.** A format without aggregates starts theirs at its own
  record, and nothing moves it.
- **What the port sends bounds the answer**: LDPC goes where the peer receives it and the port sends
  it, and no HE MCS above the port's goes. A port may lack HT, HE and LDPC. One with a 5 GHz band, or without
  DSSS/CCK or OFDM, does not build: the records are recovered for 2.4 GHz and all end in those rates.

The portable `RatePeer` supplies all negotiated legacy rates, including the
extended element. A DSSS/CCK-only association selects the 11b schedule.
Every legacy rate from data, retry and fallback is constrained to
that set: retain an admitted rate, otherwise choose the fastest admitted rate
no faster than it, or the slowest member if all are faster. This preserves
the publication budget and never adds OFDM to a B-only peer. HT/HE retain the
same constraint when their retry ladder reaches legacy rates.

Rate-control schedule literals are bounds-checked at compile time with an
array-length equality. Initial PHY-mode selection chooses those complete
records directly, by the link's format; it has no out-of-table index or clamp to
the last record.
The HT metric comparison uses the unadjusted threshold before selecting its
HE record two positions lower. Unknown peer rate encodings retain the
vendor's record-zero result. **An HE peer that receives HE-MCS 0 to 7 is sent none above 7**, a
departure from the vendor by the owner's word (2026-12-26; IEEE Std 802.11-2024, 26.15.4.1): his
record for it is HE-MCS 8, ours the next, where the link begins and which neither walk rises past. The pair
`rate-highest` of `cargo vendor-run` shows both. HT fallback uses the MAC's checked
`HtMcs::SINGLE_STREAM_MAX` value; neither path can panic while processing a
transmission.

`RateScheduleRef` retains a reference to the checked twelve-byte record, with
private fields. Its kind and record cannot be relabelled independently; the
record's attached index is read through `index()`. The arenas are arrays of
records and consumers destructure fixed record arrays. A place is an index
below sixteen, the largest arena's length, and the arena answers whether it has a
record there. On the 32-bit S31 a
handle occupies eight bytes, where a kind/index pair would take two; the
table bytes and publication budgets do not depend on it.

The rate-code maps return `Option<RecordIndex>`: an unknown code, a subtraction
underflow or a position outside the family's arena has no index. Valid
callback mappings retain their recovered values. The largest private arena
has 16 records; adding four byte-sized retry counts uses `u16`, so neither
its attached index nor the retry sum wraps.

PHY decoding first bounds each MCS code to its HT or HE wire domain;
subtracting the domain base therefore yields exactly 0–7 or 0–9. Likewise,
the retry ladder admits only MCS 0–7 or 0–9 before reversing their record
indices to 1–8 or 1–10. These subtractions cannot wrap or saturate, and an
unsupported starting rate cannot alias the highest-rate record.

The HE TXOP estimate keeps the vendor's single-precision operation order and
16-bit table result. Its checked threshold and rate bound the intermediate
integer arithmetic inside `i32`; the final halfword conversion is intentional
modulo arithmetic. When positive remaining time fits no complete symbol,
subtracting the SERVICE/tail bits produces a signed result whose stored
halfword is 65533. It must not be clamped to zero.

Rate observations carry a nonzero MPDU count and an explicit ACK outcome, or
a `BlockAckTally` whose acknowledgements cannot exceed its attempted MPDUs.
Those proofs survive through the vendor window's division; observing a
checked tally has no error path.

**What a number is, its type says.** A rate as the vendor's schedules name it is a
`RateCode`, whose meaning depends on the schedule's kind; a share of what was sent is a
`SuccessShare` of 128 parts, and a threshold gives part of it back for a good signal; an
SNR is the port contract's `Snr`, in dB. **An SNR has its sign**, a
departure from the vendor by the owner's word: he stores a signed octet and compares it
without its sign, so that -1 dB reads as 255 and a link that hears nothing keeps its rate. The pair
`rate-good` of `cargo vendor-run` shows both.

## How the rate of a frame sent alone moves

- **By one exchange**: retry pressure past six lowers the record (`rcTxUpdatePer`).
- **By all of them together** (`RateControlState::evaluate`, the vendor's `rcUpdateRate`), once
  a hundred ended and an eighth of a second passed. The share of the transmissions that
  succeeded, averaged with the one before, raises the record as a trial, settles a trial, or
  lowers it. After a raise the next waits half a second. A trial that fails
  doubles the wait, up to four seconds, **where the record cannot be lowered yet**, within an eighth
  of a second of its last move; where it is lowered in the same evaluation, the wait is half a
  second again, as the vendor's. The aggregates' walk has the same wait.
- **After the aggregates**: while its own evaluation is not due, the record is the aggregates',
  unless theirs lies within an eighth of a second behind ours.

Two things are otherwise than the vendor's, by decision. Ours is evaluated as an exchange ends and
the vendor's as the next frame is picked, so behind a pause ours is later by that one frame: the
pair `rate-evaluated` of [`cargo vendor-run`](../../../../../../tools/vendor/run/README.md) shows it.
And each peer counts its evaluations, of which every fourth judges a settled record, where the
vendor has one count for all peers (the owner's word, 2026-12-26): one client's traffic does not
decide when another's rate is judged. A time that never was is none, and not the zero of a boot.
