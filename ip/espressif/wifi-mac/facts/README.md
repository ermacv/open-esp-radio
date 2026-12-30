# The Wi-Fi MAC's facts

`type.toml` holds the registers, `unit.toml` the divisions and the accesses no
field's accessor expresses, `layouts/` the structures in RAM, `sources.toml`
what they cite. The form is the
[register model](../../../../build/registers/model/README.md)'s; the
[block](../block/README.md) renders them.

## Addresses

The receive cursors and the transmit queues' heads state `low-bits`: the word
keeps 20 bits of an address in the instance's memory, and
`RX_DESCRIPTOR_HIGH_WINDOW.ADDRESS_HIGH` is the receive cursors' high field, which
takes that memory's prefix alone. A next and a last descriptor of zero
are none (`zero-is-none`), so no structure the walker is given lies where its kept bits are
zero.

## Interrupts and the doorbell

The event status and the raw word name their clear word
(`[[interrupt-pairs]]`). `RX_CONTROL.APPEND_DESCRIPTOR_RELOAD` is a self-clearing doorbell
(`[[doorbells]]`): rom `wDev_AppendRxBlocks` sets it by a read-modify-write
and waits for the hardware to clear it, and `hal_mac_rx_enable` and
`hal_mac_rx_disable` write it back as read.

## After the block's reset

`reset` states what a run read after a pulse of the block's reset: the walker's
enable set over a base of no storage's, both cursors zero, the descriptors' window
at the internal SRAM's and the interrupt bank's enable zero, whatever the last two
held before. What it does to the key entries and to the Block Ack agreements is recorded beside the ESP32-S31's
facts (`HW_WIFIMAC_RESET_KEYS_INVALID_WORDS_KEPT_20261220`,
`HW_WIFIMAC_RESET_RX_BLOCK_ACK_CLEARED_20261220`).

## Offload formats

The RX-control timestamp source, beacon-memory mapping and reload selection,
transmitted-BSSID abort, beacon-filter abort and beacon-memory tag fields
have function-derived names. Their sources are in
[`sources.toml`](sources.toml).
Abort-length units and the tag-offset reset request's self-clear behavior
remain unestablished; the reset lane retains its existing ordinary RMW class.

`LENGTH_CONTROL.TXOP_LIST_SELECT` admits the three list slots the vendor
publishes. The software no-slot sentinel is not a writable hardware selector.
`WIFI_TXOP_ENTRY`, `WIFI_TXOP_LIST` and `WIFI_TXOP_LISTS` describe the
continuation format and its fifteen-entry/three-list geometry. They are
unplaced formats: the aperture at `TXOP_LIST_MEMORY_OFFSET` overlaps
the first six HE MPLEN words, and these formats grant no second MMIO owner
or concurrent-use authority.

`WIFI_BEACON_RX_DESCRIPTOR` describes the twelve-byte descriptor at the start
of a fixed 1-KiB beacon memory, whose place is the chip's. On the ESP32-S31 the
register model records its CPU/APB and DMA bus views as `wifi-beacon-apb` and
`wifi-beacon-dma`; these are two views of the same backing, not independent
allocations or general alias mappings. Its
buffer and next words retain raw address images outside the allocatable
`dma-window`. The descriptor is memory, not a MAC configuration register.
EOF is already one during initialization; neither it nor OWNER establishes
a completion or detach/release predicate for this special descriptor.
The model supplies no beacon-memory access owner or running offload lifecycle.
With the harts awake and the vendor's set-up of the memory alone nothing was written
there (`HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230`).

## Role contexts

The pinned role callers select these receive/VIF contexts:

| Role | Receive/VIF context | Crypto profile | Generic TSF domain |
| --- | --- | --- | --- |
| STA | 0 | 0 | 0 |
| AP | 1 | 1 | 1 |
| AP+STA | 0 and 1 | 0 and 1 | 0 and 1 |
| NAN | 2 | 2 | 2 |
| Monitor/sniffer | 3 | No separate profile established | No separate domain selected by this path |

The role selector, receive-policy operation, generic TSF index and legacy
TSF reset/time selector are different domains. In particular, legacy reset
selector 3 addresses NAN, while receive context 3 is sniffer. AP+STA composes
the two contexts; this mapping does not establish an independent APSTA
hardware bit or qualify the complete concurrent lifecycle. The unit's
combined receive plan covers the register publication only; the vendor NAN
paths do not supply an open NAN lifecycle.

All roles retain common opaque cold-init fields. Protected STA/AP also use
the opaque crypto lanes and ordinary BA-policy lanes; AP has extra BA-policy
lanes and the dedicated SoftAP TSF bit-30 sequence. NAN uses the distinct
context-two crypto profile. Its TSF enable/disable leaves preserve the
remaining opaque TSF lanes. The generic SoftAP TSF API changes bits 27/31,
whereas the dedicated AP start/stop path changes bits 30/31; those masks do
not identify either unknown gate individually.

Monitor misc dumping also programs opaque profile constants. Its separately
identified `MISC_PACKET_POLICY.EXCLUDE_FCS_FAILURE` bit 26 is cleared when
the vendor's enabled misc filter requests FCS-failed packets and set
otherwise. This names the filter intent; actual delivery is unqualified.
The open receive frontier only changes its existing class mask and preserves
this field. Pinned paths and isolated execution limits are in
[`sources.toml`](sources.toml).

## Receive filters and diagnostics

`RX_CONTROL_FRAME_DUMP` names the nine control-frame classes admitted by
the hardware dump filters. Its low half and the other high-half bits stay
opaque. `RX_ERROR_DUMP` describes only the two words decoded and configured
by the vendor's error-dump routine; the adjacent `WORD_00F0_OPAQUE` remains
an observation without that format. `NRX_ERROR` combines the existing count
with its fixed-error-code selector and enable. Configuration fields retain
the vendor's fresh-read RMW contract; code dictionaries and counter lifecycle
remain unestablished.

The pinned VHT bandwidth-signaling RTS leaf changes bit 18. Bit 22 stays
opaque and is preserved by the unit's initializer. RX-hang timing, the
BSS-color-collision producer gate and CCA
SND20 configuration also have function-derived names. Their evidence is in
[`sources.toml`](sources.toml); timing
units and the internal CCA-byte format remain unestablished.

## Collision interrupt banks

Primary `ENABLE/STATUS.TX_QUEUE_COLLISION` is bit 8. The vendor FIQ posts
TX queue collision service, whose task inspects the per-queue collision
bitmap before selecting queues for retry processing. This event alone
does not identify a queue, prove DMA detachment or establish automatic
hardware retries. HE BSS-color collision instead uses secondary INT1 bit
12. The pinned local paths and their coverage limits are recorded in
[`sources.toml`](sources.toml).

The station primary mask is `0x19a848e0`: the vendor's head's, with TX queue
collision disabled. Causes 12 and 13, which the pin enables and its handler
never tests, are not in it. HE initialization separately enables INT1 BSS-color; the open
IRQ path does not yet service INT1. The primary mask cannot suppress that
secondary source. On-air consequences have not been measured.

## Key material and receive-crypto boundaries

`ENTRY_KEY_WORD_4..7` hold bytes 16..31 of the inspected GCMP-256 and
32-byte TKIP publications. The TKIP tail contains Michael MIC-key material;
its storage alone does not establish hardware MIC computation. The
16-byte CCMP/GCMP setter leaves these words unchanged. The separate entry
clear operation zeros all ten words, as the open CCMP path does before
installation. The source and concrete execution boundaries are in
[`sources.toml`](sources.toml).

The STA/AP management-RX indicator selects framing/key-metadata handling
in its inspected consumer. The separate `ieee80211_ccmp_decrypt` path
invokes a configurable CCMP callback. This does not prove that the indicator
controls callback execution, that its AES backend runs entirely on the CPU,
or a quantified CPU saving. Selector-two bits 16/17 remain opaque.

Selector-two bits 16 and 17 are independently published. Enable always sets
bit 16; bit 17 follows a separate argument. The vendor NAN CCMP installer
selects this bank with bit 17 clear, while a generic key path derives that
argument from PMF state. Their individual hardware functions remain unknown;
the STA/AP management getter does not read this bank. The chip's HAL keeps
its existing bit-17-set association profile and does not implement NAN key
policy. Low bits 0/1/8 only have correlated enable/disable publications, and
bit 30 has no independently asserted profile. The pinned paths and 82
isolated register-publication cases are recorded in
[`sources.toml`](sources.toml).

The ordinary BA restore leaf expects three software arrays indexed by
hardware index. Its captured multicast caller passes three scalar pointers;
the isolated active-index-one case reads unrelated stack data
([`sources.toml`](sources.toml),
`BLOB_MAC_BA_SCALAR_ARRAY_CONTRACT_20261104`).
