# What the Wi-Fi MAC can do

Every ability of the ESP32-S31's Wi-Fi MAC that is known by name: what a board has shown, what is not known, and what was
tried and did not come. The facts themselves are the records that a row names, in
[`sources.toml`](../ip/espressif/wifi-mac/facts/sources.toml) unless it says otherwise; this page only gathers them. A
request that changes what a row says changes the row.

| State | It means |
| --- | --- |
| **used** | A board has shown it, and the stack uses it |
| **seen** | A board has shown it, and the stack does not use it |
| **part** | A board has shown a part; the row says what is open |
| **not had** | It was tried on a board and did not come. That is no proof that the chip has none |
| **not asked** | The vendor's code or the data sheet says so, and no board was asked |
| **none known** | No word for it was found, and the vendor's code does not use it |

A row of HE says besides whether the vendor's station announces the ability to its access point
(`BLOB_LIBNET80211_HE_CAPABILITIES_ANNOUNCED_20261231`) and whether ours does. An ability that is announced is used by the
access point as it likes, so ours announces what a board has shown and no more.

## In short

| | |
| --- | --- |
| HE to one user at 20 MHz | whole: every rate both ways, aggregates to the longest PPDU, the RTS, extended range, dual carriers |
| Answers to an access point's Trigger | the MAC gives them by itself, a QoS Null with a true power headroom, and with data where a queue is prepared for it, which ours never is |
| HE to several users at once | nothing on the stand sends it often enough to ask |
| Not had | the reception of LDPC, of 1x HE-LTF and of VHT; 106 tones; an NDP of our own |
| Departures of the hardware | answers to 40 MHz go in the primary channel alone, the second channel is not sensed, HE's TXOP sets no NAV |

## HE: one user

| Ability | State | What is known | What is not | Vendor | Ours |
| --- | --- | --- | --- | --- | --- |
| HE SU, 20 MHz, HE-MCS 0 to 9 | **used** | Both ways, alone and in aggregates (`HW_WIFIMAC_HE_SU_AT_EVERY_MCS_20261230`) | | yes | yes |
| Guard intervals of 0.8, 1.6 and 3.2 µs with 2x and 4x HE-LTF | **used** | The same record | | yes | yes |
| Aggregates of HE | **used** | 59 frames, 5.29 ms, and 77 200 octets in one PPDU (`HW_WIFIMAC_HE_SU_TO_ITS_BOUNDS_20261230`, `HW_WIFIMAC_HE_SU_ABOVE_65535_OCTETS_20261230`) | | | |
| A frame alone in HE (S-MPDU) | **used** | Its length is the frame's and the delimiter's. With the padding counted, as the vendor does, the PPDU breaks (`HW_WIFIMAC_S_MPDU_BY_ITS_PADDED_LENGTH_BREAKS_20261231`) | Why | | |
| Extended range, 242 tones (HE ER SU) | **seen** | Both ways at HE-MCS 0 to 2 (`HW_WIFIMAC_HE_ER_SU_LDPC_AND_1X_LTF_20261231`) | What it gives on a weak link | not said | no |
| Dual carrier modulation (DCM) | **seen** | Both ways at HE-MCS 0, 1, 3 and 4 (`HW_WIFIMAC_HE_SU_BY_DUAL_CARRIERS_20261231`) | What it gives on a weak link | yes | no |
| STBC of one stream, received | **part** | An earlier stack took such frames of an access point, with no word written (`HIL_OPEN_HE20_STBC_NSTS_2026_07_30`) | Whether this one does: nobody on the stand sends it | yes | no |
| LDPC, sent | **seen** | Taken whole by two access points and by a laptop (`HIL_OPEN_HE20_LDPC_MATRIX_2026_07_30`, `HW_WIFIMAC_1X_LTF_AND_106_TONES_ARE_TAKEN_BY_NOBODY_20261231`) | Of no use by itself: one bit announces both directions | no | no |
| LDPC, received | **not had** | The receiver refuses by the signal field and does not try (`HW_WIFIMAC_REFUSED_BY_THE_SIGNAL_FIELD_20261231`). No bit of its block lets it in, turned one at a time (`HW_WIFIBB_NO_BIT_LETS_LDPC_IN_20261231`, the baseband's facts) | Whether a switch of two bits, or one elsewhere, exists | no | no |
| 1x HE-LTF | **not had** | Refused by our receiver; what we send with it nobody takes, so no rate of ours chooses it, whatever a peer receives (`HW_WIFIMAC_1X_LTF_COSTS_AN_ACCESS_POINT_ITS_CHAINS_20270101`) | Whether what is sent is what its signal field says | no | no |
| Extended range, 106 tones | **not had** | The same. The PPDU lasts as long as one of 242 tones | The same | no | no |
| HE at 40 MHz | **not asked** | The data sheet says 20 MHz alone | Whether the transmitter sends it | no | no |

## HE: several users, and the answers to a Trigger

The MAC answers a Trigger within a SIFS by itself, once an HE association gave it the station's identifier.

| Ability | State | What is known | What is not | Vendor | Ours |
| --- | --- | --- | --- | --- | --- |
| Basic Trigger and buffer status poll (BSRP) | **seen** | Answered by itself with a QoS Null, 200 of 200, to one station and among several (`HW_WIFIMAC_TRIGGER_ANSWERS_20261224`, `HW_WIFIMAC_TRIGGER_ANSWERS_BROADCAST_20261224`). It tells the count of queue 0 as TID 0's, or, where TIDs are let go for a Trigger, zero for each (`HW_WIFIMAC_WHAT_AN_ANSWER_TO_A_TRIGGER_HOLDS_20261231`); where a chain waits in a prepared queue, that queue's count (`HW_WIFIMAC_QUEUE_SIZE_IN_AN_ANSWER_WITH_DATA_20261231`) | An access point of ours takes no answer (`HW_WIFIMAC_NO_ANSWER_TO_A_TRIGGER_RECEIVED_20261231`) | yes | by the format |
| A Trigger answered with data (uplink OFDMA) | **seen** | Queues 0 to 3, once prepared: as many whole frames as have room, the rest by the next Trigger or by the queue's own turn, with one end (`HW_WIFIMAC_A_TRIGGER_ANSWERED_WITH_DATA_20261231`, `HW_WIFIMAC_ENDS_OF_AN_ANSWER_WITH_DATA_20261231`). Nothing of ours prepares a queue | Sealed frames, two queues at once, an access point that is not ours | yes | no |
| MU-RTS | **seen** | Answered with a CTS (`HW_WIFIMAC_TRIGGER_ANSWERS_20261224`) | By a foreign access point | yes | by the format |
| MU-BAR | **seen** | Answered where the TIDs are let go for a Trigger, with a QoS Null where no agreement is open (the same) | By a foreign access point | yes | by the format |
| NDP feedback report | **part** | Answered by itself (`HW_WIFIMAC_NDP_FEEDBACK_REPORT_20261231`) | How the MAC is told to say that something waits: the bit stood at zero in every row | yes | no |
| Carrier sense asked for by a Trigger | **seen** | Minded, by whose reservation it is (`HW_WIFIMAC_NAV_BY_WHOSE_RESERVATION_20261231`) | | | |
| Response scheduling within a frame (TRS) | **seen** | Answered by itself, by one bit that stands set after a reset (`HW_WIFIMAC_TRS_IS_ANSWERED_20261231`) | Whether it can acknowledge the frame, as the standard asks: by its length the answer is a QoS Null alone | yes | no |
| Units for whoever comes (UORA) | **not had** | Not one of 200 Triggers a row was taken, with something waiting or not, whatever the two windows of `UORA_CONTROL` (`HW_WIFIMAC_NO_UNIT_FOR_ALL_IS_CONTENDED_FOR_20261231`), with a chain in a prepared queue, and with each of that word's eighteen other bits set by itself (`HW_WIFIMAC_NO_BIT_BESIDE_UORA_CONTENDS_20270102`) | Whether two bits at once or another word wake it | no | no |
| Power headroom in an answer | **seen** | The MAC writes it, and it is true over 20 dB; the power follows what the Trigger asks (`HW_WIFIMAC_POWER_HEADROOM_IN_AN_ANSWER_20261231`) | | no | no |
| Downlink OFDMA (HE MU by units) | **not asked** | The identifier of an association is the whole switch (`BLOB_LIBPP_HE_MU_USER_20261231`) | Whether a unit comes whole: the stand's router sends hardly one | yes | by the format |
| Downlink MU-MIMO | **not asked** | The vendor writes nothing for it | The same | yes | not looked at |
| Uplink MU-MIMO | **not asked** | The vendor announces the form of a part of the band | What the MAC needs | yes | no |
| BlockAck to several stations, as the answer to our frames | **not asked** | The vendor expects the MAC to take our part by the identifier (`BLOB_LIBPP_MULTI_STA_BA_CHECK`) | Whether it does | | |
| MU EDCA | **seen** | The MAC starts the timer behind an acknowledged answer with data and holds a prepared queue back by its AIFSN; the windows are the software's (`HW_WIFIMAC_MU_EDCA_TIMER_AND_AIFSN_20261231`). Nothing of ours writes the element's values | Of queues 0, 1 and 3 | yes | no |

## HE: the rest

| Ability | State | What is known | What is not | Vendor | Ours |
| --- | --- | --- | --- | --- | --- |
| The answer to a sounding (beamformee) | **part** | An announcement at an ordinary rate is taken (`HW_WIFIMAC_NDP_ANNOUNCEMENT_TAKEN_20261231`); one in VHT is not heard (`HW_WIFIMAC_NO_ANNOUNCEMENT_HEARD_IN_VHT_20261231`) | Whether a report goes, and what a beam brings: nobody on the stand sounds in HE at an ordinary rate | yes | yes |
| Channel quality report (CQI) | **not asked** | A kind of the same report, by the access point's request | Whether it goes | yes | no |
| An NDP of our own | **not had** | A length of zero sends nothing (`HW_WIFIMAC_NO_PPDU_OF_NO_OCTETS_20261231`) | Another way: the vendor's code has none | | |
| Buffer status in our own frames | **part** | The MAC writes a BSR Control into an aggregate of a queue prepared for a Trigger, and writes the QoS Control's size in an answer to a Trigger alone (`HW_WIFIMAC_QUEUE_SIZE_IN_AN_ANSWER_WITH_DATA_20261231`, `HW_WIFIMAC_BSR_CONTROL_OF_A_PREPARED_QUEUE_20261231`, `HW_WIFIMAC_BUFFER_STATUS_COUNTS_20261231`). We say "not known" there, which the standard admits | Whether an access point makes use of it | yes | no |
| Operating mode control | **part** | A word of the software's goes in the HE Control as it stands. Received, QoS Data with such a field is acknowledged, opened and handed over as without it, alone and in aggregates (`HW_WIFIMAC_HT_CONTROL_RECEIVED_20270101`) | The exchange with another's access point or client | yes | no |
| BSS colour in what we send | **used** | As asked for (`HW_WIFIMAC_HE_SU_AT_EVERY_MCS_20261230`); a station follows its network's beacons and the changes that it announces. The MAC's own answers to a Trigger take it from the MAC's word at once, and carry zero while its enable is clear (`HW_WIFIMAC_COLOR_OF_AN_ANSWER_TO_A_TRIGGER_20261231`) | | | |
| A collision of colours | **seen** | The map at once; the collision at the end of a time, from a number of frames on, with a raw interrupt (`HW_WIFIMAC_COLOR_MAP_AND_COLLISION_20261231`). Nothing of ours reads it | | | |
| Rest within a PPDU for another station | **seen** | With `RX_PS_ENABLE` within PPDUs of the own colour. Neither we nor the vendor set it (`HW_WIFIMAC_DOZE_WITHIN_A_PPDU_20261231`) | What it saves; a frame one SIFS behind | not said | no |
| Two NAVs | **part** | A stranger's reservation and the own network's are told apart, and each ends the other's (`HW_WIFIMAC_NAV_ENDED_BY_THE_OTHER_KIND_20261231`) | Whether there are two, or one that knows whose it is | | |
| A NAV by the TXOP of HE's signal field | **not had** | None is set, under the vendor's firmware neither; a departure, marked in the driver's `capabilities.rs` (`HW_WIFIMAC_NO_NAV_BY_THE_TXOP_OF_HE_20261231`, `HW_WIFIMAC_THE_VENDORS_HAS_NO_NAV_BY_THE_TXOP_OF_HE_20261231`) | Whether a setting that nobody writes does it | | |
| The TXOP in what we send | **seen** | The software's or the MAC's own, by one bit (`HW_WIFIMAC_TXOP_OF_HE_BY_SOFTWARE_20261231`) | What the MAC says behind an RTS | | |
| Target wake time (TWT) | **not asked** | Software over two timers of the MAC | All of it on a board | yes | no |
| A network behind another's beacon (multiple BSSIDs) | **seen** | Beside HE the MAC takes the whole set for the station's: the beacons of the one that sends them, and frames of each member, which it acknowledges too. Without HE, or without the set, nothing of another member comes (`HW_WIFIMAC_A_SET_OF_BSSIDS_BESIDE_HE_20270101`). A station joined by HT may be told both: it answers as before (`HW_WIFIMAC_ANSWERS_OF_HT_BESIDE_THE_WORDS_OF_HE_20270101`). Nothing of ours tells it yet | A Trigger; a protected beacon; what the bit does that the vendor sets for a hidden network | yes | no |
| Spatial reuse | **none known** | The vendor reads the element and uses none of it | Whether the hardware has a threshold | no | no |

## HT, OFDM and 802.11b

| Ability | State | What is known | What is not |
| --- | --- | --- | --- |
| 802.11b and OFDM, both ways | **used** | | |
| HT-MCS 0 to 7 at 20 and 40 MHz, the short guard interval | **used** | `HW_WIFIMAC_SHORT_GUARD_AT_20_MHZ_20261118`, `HW_WIFIMAC_SHORT_GUARD_AT_40_MHZ_20261229` | |
| Aggregates, and the BlockAck both ways | **used** | Eight receive agreements in the MAC (`HW_WIFIMAC_RX_AGREEMENTS_IN_EIGHT_ENTRIES_20261225`); the software puts the frames in order and repeats them | |
| LDPC in HT | **not had** | The receiver refuses it, and a laptop takes none of what we send (`HW_WIFIMAC_REFUSED_BY_THE_SIGNAL_FIELD_20261231`) | |
| VHT, received | **not had** | None by the two bits that were tried (`HW_WIFIMAC_NO_ANNOUNCEMENT_HEARD_IN_VHT_20261231` and the baseband's facts) | Whether another setting does it |
| A-MSDU, received | **part** | Between two boards whole (`HW_WIFIMAC_RX_AMSDU_MATRIX_20261118`); of one make of access point each was acknowledged and lost (`HW_WIFIMAC_RX_AMSDU_LOST_FROM_MT76_20261101`). We refuse it within an agreement | Why they were lost |
| Fragments | **used** | Acknowledged; the software joins them (`HW_WIFIMAC_ACKNOWLEDGES_FRAGMENTS_AND_HIDES_NO_DUPLICATE_20261230`) | |
| The second channel sensed at 40 MHz | **not had** | A chain goes into a busy one (`HW_WIFIMAC_SECOND_CHANNEL_NOT_SENSED_20261224`) | A setting that makes it wait |
| An answer to 40 MHz as wide as the frame | **not had** | It goes in the primary channel, under the vendor's firmware too (`HW_WIFIMAC_ANSWER_WIDTH_HAS_NO_BIT_20261230`, `HW_WIFIMAC_THE_VENDORS_ANSWERS_40_MHZ_IN_THE_PRIMARY_CHANNEL_20261231`) | |
| The vendor's long range rates | **not asked** | Two rate codes and a switch of the PHY (`BLOB_LIBPP_LONG_RANGE_RATES_20261226`) | All of it on a board |

## What the MAC does without the processor

| Ability | State | What is known | What is not |
| --- | --- | --- | --- |
| Ack, CTS and BlockAck within a SIFS; RTS before a chain | **used** | `HW_WIFIMAC_TX_ONE_RTS_A_CHAIN_20261225` | |
| Contention of eight transmit queues | **used** | All eight are alike (`HW_WIFIMAC_EIGHT_TX_QUEUES_ALIKE_20261227`) | |
| CCMP-128, data and management frames | **used** | Seals and opens (`HW_WIFIMAC_MANAGEMENT_SEALED_20261224`, `HW_WIFIMAC_MANAGEMENT_OPENED_20261224`) | |
| GCMP, TKIP, WEP and SMS4 | **not asked** | The key entry has a code for each (`BLOB_MAC_KEY_CIPHER_FORMAT_20261104`) | All of them on a board |
| Two roles at once | **seen** | A station of one network and the access point of another, a group key of one Key ID in each (`HW_WIFIMAC_ONE_KEY_ID_IN_BOTH_ROLES_20261225`) | |
| Frames to a group's address | **used** | A station receives those to every group, with none named to the MAC (`HW_WIFIMAC_EVERY_GROUP_IS_RECEIVED_20270102`) | |
| Beacons at their time | **used** | Queue 4 (`HW_WIFIMAC_BEACON_ON_QUEUE_4_20261227`) | |
| The last receive buffer kept for a frame that matters | **used** | By a table of rules (`HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230`) | |
| What is received sorted into rings, by TID or access category | **none known** | One ring, and the vendor's software has one list behind it (`BLOB_LIBPP_ONE_RECEIVE_RING_20270101`) | What registers without a name do |
| Fewer interrupts: one for a number of received units | **used** | `HW_WIFIMAC_RX_UNITS_PER_INTERRUPT_20261228` | |
| Chains sent one behind another in a TXOP | **not asked** | Three lists of fifteen (`BLOB_MAC_TXOP_LIST_20261103`) | What becomes of a list behind a lost answer |
| Beacons that say nothing new kept from the processor | **not asked** | The filter and its checksum (`BLOB_MAC_BEACON_FILTER_ABORT_20261103`) | Which beacons it keeps back |
| A memory for a beacon alone, for a chip that sleeps | **not asked** | Its descriptor and its place (`BLOB_MAC_BEACON_RX_MEMORY_20261103`) | Whether the MAC writes it, and when |
| Channel estimates (CSI) | **not asked** | The switch and its choices (`BLOB_LIBPP_HAL_MAC_SET_CSI`, `BLOB_LIBPP_TEST_HAL_CSI`) | All of it on a board |
| All that is on the air received (monitor) | **part** | The vendor's order of its switches (`BLOB_LIBPP_HAL_SNIFFER_ENABLE`); an earlier stack ran it (`OPEN_DRIVER_PROMISCUOUS_RX_FRONTIER`) | The role on this stack |
| The numbering of frames, and repeats by itself | **none known** | The vendor's software does both | |

## What stands in the way

- **A sender.** HE MU, Triggers for data, a sounding at an ordinary rate and STBC want an access point that sends them. The
  stand's router sends hardly any, and a board of ours sends Triggers alone.
- **A receiver.** What our answer to a Trigger holds is read by the laptop's radio, once it is told whose answers to read
  (`he_sniffer_params` of its driver). It reads no answer to a TRS and none without octets, as the NDP feedback report is.
- **A weak link.** What extended range, dual carriers and STBC are worth is measured where a frame nearly fails. The boards
  stand 30 cm apart.
- **Words without a name.** Of 1 131 fields in the MAC's facts 288 have none. An ability may lie in one of them.
