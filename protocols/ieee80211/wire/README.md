# IEEE 802.11 wire formats

`oer-protocols-ieee80211-wire`: allocation-free IEEE 802.11 frame formats, parsers, encoders
and the constants of the standard. Fixed-width fields use `oer-portable-values-wire::bitfield!`
declarations with standard-clause sources; bounded readers and writers handle
byte streams. The crate holds no time, policy or state: it has no normal
dependency on `oer-portable-values-time` or on an IEEE 802.11 crate above it
(`oer-tools-test-layers`). Mutable exchange state, timing and selection policy belong
to upper-mac, the role cores and the runtime. The lower-MAC port's codecs live
here: the data and management MAC header (`frame::MacHeader`) with its QoS
Control field, the legacy rates of the Supported Rates elements (`rates`) and
the header geometry of a monitor-injected MPDU (`monitor_injection`).

Besides the frame bodies of the roles, the formats include the Frame Control
field with named management and control subtypes, the management MAC header
(`management::ManagementHeader`), Sequence Control access, the Block Ack
Action and Compressed BlockAckReq codecs, the Timestamp field and the time
unit (`tsf`), status and reason codes (`status`), the EAPOL-Key Key Information field and KDEs (`eapol`), the SAE
Commit and Confirm body codecs, whose scalar, element and confirm are byte
values for `oer-protocols-ieee80211-core-security-rsn` to interpret, and extension element IDs
(`sae`), the AAD and nonce of a CCMP-protected MPDU (`ccmp::protected`),
the BIP Management MIC element (`bip`), single information elements
(`element`), RSN element and RSNXE encoders, an access point's beacon and probe
response written whole from its BSS (`beacon::ApBss`), the HE-SIG-B user field codecs
and the HE Capabilities element of a 20 MHz-only, one-stream 2.4 GHz station
from its named HE MAC and PHY capability fields (`he::he_capability_ie`).
The chip's RX-report SIG-B streams live in the S31 MAC.

Production code forbids unsafe and denies every sans-IO panic lint, including
`disallowed_methods` and `disallowed_macros`. Its local Clippy configuration
retains the common workspace bans and the complete sans-IO catalogue. Tests
may assert; shared `test-support` builds keep the production code's policy.
Fixed fields retain array widths through compile-time offset admission.
Counted RSN lists retain complete borrowed byte spans and yield fixed arrays.
The writers of an access point's own frames take an array that holds their
longest frame, which the build checks, and answer its length.

## Known defects

- **Channel 14 is admitted regardless of the regulatory domain and the PHY.**
  `channel.rs::Ghz2_4Channel::new` accepts channel 14 at 20 MHz, while
  the ESP32-S31 PHY rejects it (`PhyChipChannelRequest::validate`). A caller
  gets a channel the radio cannot tune and that most countries forbid.
  Channel 14 is legal only where the regulatory domain allows it and the PHY
  supports it.
- **A-MSDU subframes are parsed lazily** (`data.rs::AmsduSubframes`): a
  malformed later subframe surfaces only after earlier ones were yielded.
- **`ccmp.rs::ccmp_header`** is a public, unvalidated header builder with
  only test callers.
- **Listen Interval** is read and dropped (`ap.rs::parse_ap_management_request`):
  an access point cannot bound what it keeps for a sleeping client by it.

Channels hold a one-byte index into a const table of admitted geometries;
frequency accessors and `RadioChannel::span` are total table reads. PHY rates
hold only their parameters; exhaustive const maps supply rates and N_DBPS. PPDU duration
calculation returns `None` when microseconds do not fit in `u32`; aggregate
admission refuses that candidate. Owned byte prefixes retain a `Length`
proof, and width-proved field setters do not revalidate encoder values.

Production code denies unwrap, expect, panic, unreachable, todo, unimplemented,
indexing/slicing and arithmetic-side-effect Clippy lints without local exceptions.
