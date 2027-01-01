//! The pair of `hal_init`: the MAC's cold start in its one call, against ours
//! (`ResetMac::begin_cold_start`, `StartingMac::look` and `ReadyMac::configure`), which the port runs
//! on the MAC at its reset, with the powers and the opening of the core (`PreparedMac::open`) and of
//! the interrupt banks, which its run's start makes behind the tuned channel.
//!
//! **The operating system.** The vendor's start calls its system through a
//! table of functions, `g_osi_funcs_p`. The pair gives the table as memory and
//! its members as code, two or three instructions each, and the machine runs
//! them as it runs the vendor's. A member the pair does not give is zero, so a
//! call of it stops the run. Ours is answered the same by the platform its
//! preparation asks, and the coexistence's priorities are both sides' of the vendor's table, where
//! the four events of the start have four. Every answer is another number, so that an exchange
//! shows.
//!
//! The library's installer of the ROM's table runs first
//! ([`super::MAC_INSTALLER`]).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Contents, Segment};
use oer_ip_espressif_wifi_bb_block::registers::agc_init_high_control;
use oer_ip_espressif_wifi_mac_block::registers::{
    ack_rate_table, address_high, beamforming, bssid_high, channel_tx_offset_control, control,
    core_enable_control, cts_rate_table, delay_primary, delay_secondary, enable,
    interrupt_1_enable, last_rx_buffer_control, ofdma_tb_and_beamforming, policy,
    radio_init_control, rx_control, rx_csi_control, rx_descriptor_high_window,
    rx_descriptor_lower_limit, rx_descriptor_upper_limit, word_007c_opaque,
};
use oer_ip_espressif_wifi_mac_block::{MacAddress, RxUnitsPerInterrupt};
use oer_ip_espressif_wifi_mac_block::{TxPowerEntry, TxPowerIndex, TxPowerPair, TxPowerTable};
use oer_ip_espressif_wifi_mac_model::words;
use oer_portable_machine_model::offset;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Region, Width};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::at_reset;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::with_mac_parts;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::init::{
    MacColdStartConfig, MacDelayEntropy, Started,
};
use oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::left_out::{Gone, left_out};
use super::{Devices, Made, Pair, Pointee, Start, Step, Structures};

/// The pair's one case: the MAC at its reset, ready at its first question.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cold;

const CASES: [Cold; 1] = [Cold];

/// What each word reads first: every other bit, the ready bit among them, so
/// that a set and a clear both show.
const FILL: u32 = 0x5555_5555;

/// The system's random number: the third of eleven delay slots.
const RANDOM: u8 = 14;
/// The slow clock's calibration.
const CALIBRATION: u8 = 21;
/// The rate whose period in the vendor's scale is [`CALIBRATION`]: 21 steps of 1/4096 us.
const SLOW_CLOCK: SlowClockPeriod = match SlowClockPeriod::of(Hertz::constant::<195_047_619>()) {
    Some(period) => period,
    None => panic!("the word holds its period"),
};
/// A rate's two powers: its number and these. The table's fields hold six bits,
/// in which no two of the fifty-two are the same.
const PRIMARY: u8 = 1;
const ALTERNATE: u8 = 33;

/// The addresses ours publishes at its end.
const STATION: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
const ACCESS_POINT: [u8; 6] = [0x02, 0x66, 0x77, 0x88, 0x99, 0xaa];

/// The pointers of the library's data to what [`operating_system`] gives.
pub(super) const OPERATING_SYSTEM: [(&str, Pointee); 2] = [
    ("g_osi_funcs_p", Pointee::Given(TABLE)),
    ("ptr_beacon_offset_funcs", Pointee::Given(EMPTY)),
];

/// The pair.
pub const PAIR: Pair<Cold> = Pair {
    name: "mac-start",
    vendor: "hal_init",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::ReadyMac::configure",
    start: Start::MacInstalled,
    first: None,
    arguments: |_| Vec::new(),
    structures: Some(Structures {
        given: |_| operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &OPERATING_SYSTEM,
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::Its {
        fills: &[FILL, OTHERS],
        why: "each bit both ways, but the handshake's answer, without which the vendor waits for ever",
    },
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "the walker is off before the MAC is asked",
        "the core is held through the configuration, where the vendor masks and clears the bank",
        "the bank opens behind the preparation, for the causes with a handler alone",
        "of a receive bits 5 and 24 are open and its success is closed, which the vendor opens too",
        "the second bank stays closed",
        "the receive buffers' words are the ring's cold publication's, the MAC's two limits round the \
         image's DMA memory among them",
        "the powers are written behind the preparation, before the core opens",
        "two words shared with the PHY are written by the block's reset",
        "reads whose value nothing takes are left out",
        "the two interface addresses follow, and both contexts are closed",
        "the wait for the ready edge has a bound",
        "the MAC tells of eight units of a PPDU by one interrupt, where the vendor stores one",
        "the last receive buffer is kept for four of the vendor's six rules, at the first four places",
        "the packet padding of HE is the start's, the longest, behind the words of HE",
    ],
    expected: super::Expected::from_the_start(expected),
};

/// The complement, but for the handshake's answer: what a step of the vendor's that ours leaves out writes where the bit
/// stands so already from the one shows from the other.
const OTHERS: u32 = !FILL | 1;

/// The system's table, its members' code, sixteen octets each, the memory its
/// allocator gives (the ROM's table of the MAC's functions), and a table of
/// another library, of which the installer copies entries: empty, so that a
/// call of one stops the run.
const TABLE: Address<Space> = Address::new(0xfffc_0000);
const MEMBERS: Address<Space> = Address::new(0xfffb_0000);
const ALLOCATED: Address<Space> = Address::new(0xfffa_0000);
const EMPTY: Address<Space> = Address::new(0xfff9_0000);
const MEMBER_BYTES: u32 = 16;
/// The coexistence's table of priorities, which the vendor's system reads an event's from.
const PRIORITIES: Address<Space> = Address::new(0xffff_0000);

/// The code the pair gives, each piece at its place after [`MEMBERS`].
#[derive(Clone, Copy)]
enum Member {
    Returns,
    EnvIsChip,
    Random,
    SlowclkCalGet,
    CallocInternal,
    CoexPtiGet,
    PhyGetMaxPwr,
}

impl Member {
    const ALL: [Self; 7] = [
        Self::Returns,
        Self::EnvIsChip,
        Self::Random,
        Self::SlowclkCalGet,
        Self::CallocInternal,
        Self::CoexPtiGet,
        Self::PhyGetMaxPwr,
    ];

    const fn at(self) -> Address<Space> {
        Address::new(
            MEMBERS
                .get()
                .wrapping_add((self as u32).wrapping_mul(MEMBER_BYTES)),
        )
    }

    fn code(self) -> [u8; MEMBER_BYTES as usize] {
        const RETURN: [u8; 2] = 0x8082_u16.to_le_bytes();
        // `c.li a0, value`.
        let answer = |value: u8| (0x4501_u16 | u16::from(value & 0x1f) << 2).to_le_bytes();
        let instructions: Vec<u8> = match self {
            Self::Returns => RETURN.to_vec(),
            Self::EnvIsChip => [answer(1), RETURN].concat(),
            Self::Random => [answer(RANDOM), RETURN].concat(),
            Self::SlowclkCalGet => [answer(CALIBRATION), RETURN].concat(),
            // `lui a0, ALLOCATED`.
            Self::CallocInternal => {
                [&(ALLOCATED.get() | 0x537).to_le_bytes()[..], &RETURN].concat()
            }
            // `c.lui a2, PRIORITIES; c.add a0, a2; lbu a0, 0(a0); sb a0, 0(a1)`: the event's
            // entry of the table, stored where the caller points; `c.li a0, 0`.
            Self::CoexPtiGet => [
                &0x7641_u16.to_le_bytes()[..],
                &0x9532_u16.to_le_bytes(),
                &0x0005_4503_u32.to_le_bytes(),
                &0x00a5_8023_u32.to_le_bytes(),
                &answer(0),
                &RETURN,
            ]
            .concat(),
            // `c.addi a0, 1; sb a0, 0(a1); addi a0, a0, 32; sb a0, 1(a1)`.
            Self::PhyGetMaxPwr => [
                &0x0505_u16.to_le_bytes()[..],
                &0x00a5_8023_u32.to_le_bytes(),
                &0x0205_0513_u32.to_le_bytes(),
                &0x00a5_80a3_u32.to_le_bytes(),
                &RETURN,
            ]
            .concat(),
        };
        core::array::from_fn(|at| instructions.get(at).copied().unwrap_or(0))
    }
}

/// The names the vendor's calls reach outside the MAC library, each at the
/// pair's own code: the log's, which return, and the PHY's power of a rate, in
/// place of the ROM's, which reads a PHY that no start here registered.
pub const OUTSIDE: [(&str, Address<Space>); 6] = [
    ("pp_printf", Member::Returns.at()),
    ("wifi_log", Member::Returns.at()),
    ("sprintf", Member::Returns.at()),
    ("phy_get_max_pwr", Member::PhyGetMaxPwr.at()),
    // The C library's, which a pair that reaches it answers: no segment holds this.
    ("floor", Address::new(0xfffe_0100)),
    // The system's, which a pair that reaches it answers where the assertion holds. One that
    // fails stops the run, for no segment holds this either.
    ("wifi_assert", Address::new(0xfffe_0200)),
];

/// The members of the system's table that the start calls, by their offsets.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_wifi/include/esp_private/wifi_os_adapter.h`,
/// `wifi_osi_funcs_t` for this chip: 0x200 octets.
const TABLE_BYTES: usize = 0x200;
const CALLED: [(usize, Member); 5] = [
    (0x4, Member::EnvIsChip),
    (0x144, Member::Random),
    (0x148, Member::SlowclkCalGet),
    (0x160, Member::CallocInternal),
    (0x1a8, Member::CoexPtiGet),
];

/// The structures: the table, the members' code, the two memories, and the priorities.
pub(super) fn operating_system() -> Vec<Segment> {
    let mut table = vec![0_u8; TABLE_BYTES];
    for (offset, member) in CALLED {
        if let Some(word) = table.get_mut(offset..offset.saturating_add(4)) {
            word.copy_from_slice(&member.at().get().to_le_bytes());
        }
    }
    let code = Member::ALL.into_iter().flat_map(Member::code).collect();
    vec![
        Segment::new(TABLE, Contents::Data(table)),
        Segment::new(MEMBERS, Contents::Code(code)),
        Segment::new(ALLOCATED, Contents::Data(vec![0; 0x800])),
        Segment::new(EMPTY, Contents::ReadOnly(vec![0; 0x100])),
        Segment::new(
            PRIORITIES,
            Contents::ReadOnly(
                oer_soc_espressif_family_radio_coex::PRIORITIES
                    .map(|priority| priority.index().to_u8())
                    .to_vec(),
            ),
        ),
    ]
}

/// Ours with the same answer.
struct Platform;

impl MacDelayEntropy for Platform {
    fn mac_delay_random(&mut self) -> u32 {
        RANDOM.into()
    }
}

/// The powers that the pair's own [`Member::PhyGetMaxPwr`] gives the vendor.
pub(super) fn powers() -> TxPowerTable {
    TxPowerTable::new(TxPowerEntry::every().map(|entry| {
        let rate = entry.index().to_u8();
        TxPowerPair {
            primary: TxPowerIndex::of_code(rate.wrapping_add(PRIMARY)),
            alternate: TxPowerIndex::of_code(rate.wrapping_add(ALTERNATE)),
        }
    }))
}

fn run_ours<'c>(
    _case: Cold,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_mac_parts(log, |mut parts| {
        let config = MacColdStartConfig {
            addresses: oer_ip_espressif_wifi_mac_block::Addresses {
                station: MacAddress::new(STATION),
                access_point: MacAddress::new(ACCESS_POINT),
            },
            slow_clock: SLOW_CLOCK,
        };
        let starting = at_reset(parts.access).begin_cold_start(&mut parts.walker);
        let Started::Ready(ready) = starting.look() else {
            return Err("a MAC that is ready is not found so".to_owned());
        };
        let prepared = ready.configure(
            &mut parts.walker,
            &mut Platform,
            config,
            RxUnitsPerInterrupt::Eight,
        );
        let mut open = prepared.open(&powers());
        open.mac_mut().open_interrupts();
        // Before the MAC is let go, which stops its timers.
        Ok(Made::accesses(log))
    })
}

/// The words of the MAC's block the expectation names, by their offsets.
mod word {
    use oer_ip_espressif_wifi_mac_block::registers::{
        address_high, address_low, bssid_high, channel_tx_offset_control, control,
        core_enable_control, he_packet_padding, immediate_response, last_rx_buffer_control,
        last_rx_rule_mask, last_rx_rule_pattern, last_rx_rule_place, multi_bssid_control, policy,
        radio_init_control, rx_csi_control, rx_descriptor_base, rx_descriptor_high_window,
        rx_descriptor_lower_limit, rx_descriptor_upper_limit, tb_ru_power, word_007c_opaque,
    };

    use super::{Offset, offset};

    /// The two interface addresses, two words each, low and high.
    pub const ADDRESSES: [[Offset; 2]; 2] = [
        [offset!(address_low::OFFSET), offset!(address_high::OFFSET)],
        [
            offset!(address_low::OFFSET + address_low::STRIDE),
            offset!(address_high::OFFSET + address_high::STRIDE),
        ],
    ];
    /// `mac_rxbuf_init`'s.
    pub const RECEIVE_BUFFERS: [Offset; 5] = [
        offset!(rx_descriptor_upper_limit::OFFSET),
        offset!(rx_descriptor_lower_limit::OFFSET),
        offset!(rx_descriptor_high_window::OFFSET),
        offset!(word_007c_opaque::OFFSET),
        offset!(rx_descriptor_base::OFFSET),
    ];
    /// The radio's shared initialization word and the PHY's rate on the analog
    /// bus.
    pub const SHARED: [Offset; 2] = [
        offset!(radio_init_control::OFFSET),
        offset!(channel_tx_offset_control::OFFSET),
    ];
    /// The words of the MAC's own powers, from the first to the last: `hal_init_tx_pwr`'s.
    pub const POWERS: core::ops::RangeInclusive<Offset> = offset!(immediate_response::OFFSET)
        ..=offset!(tb_ru_power::OFFSET + (tb_ru_power::COUNT - 1) * tb_ru_power::STRIDE);
    /// The word both sides read twice before two of its writes.
    pub const READ_TWICE: Offset = offset!(multi_bssid_control::OFFSET);
    /// The core's gates and the MAC's control.
    pub const GATES: Offset = offset!(core_enable_control::OFFSET);
    pub const CONTROL: Offset = offset!(control::OFFSET);
    /// The receive control whose second octet says how many units one interrupt tells of.
    pub const RECEIVE_CONTROL: Offset = offset!(rx_csi_control::OFFSET);
    /// The three words of each rule of the last receive buffer, and the word that turns the rules on.
    pub const RULES: [[Offset; 3]; last_rx_rule_place::COUNT] = [
        rule::<0>(),
        rule::<1>(),
        rule::<2>(),
        rule::<3>(),
        rule::<4>(),
        rule::<5>(),
        rule::<6>(),
    ];
    const fn rule<const K: usize>() -> [Offset; 3] {
        [
            offset!(
                last_rx_rule_place::OFFSET.wrapping_add(K.wrapping_mul(last_rx_rule_place::STRIDE))
            ),
            offset!(
                last_rx_rule_pattern::OFFSET
                    .wrapping_add(K.wrapping_mul(last_rx_rule_pattern::STRIDE))
            ),
            offset!(
                last_rx_rule_mask::OFFSET.wrapping_add(K.wrapping_mul(last_rx_rule_mask::STRIDE))
            ),
        ]
    }
    pub const RULES_ON: Offset = offset!(last_rx_buffer_control::OFFSET);
    pub const HE_PACKET_PADDING: Offset = offset!(he_packet_padding::OFFSET);
    /// The receive policy of the station and of the access point, and the high word of the BSSID of each.
    pub const POLICY: [Offset; 2] = [
        offset!(policy::OFFSET),
        offset!(policy::OFFSET + policy::STRIDE),
    ];
    pub const BSSID_HIGH: [Offset; 2] = [
        offset!(bssid_high::OFFSET),
        offset!(bssid_high::OFFSET + bssid_high::STRIDE),
    ];
}

/// The walker's enable in its control word; the core's four gates; the stop
/// request of the control word; a receive address valid.
const WALKER_ENABLE: u32 = rx_control::WALKER_ENABLE_MASK;
const GATES_CLOSED: u32 = core_enable_control::BITS_4_7_OPAQUE_MASK;
pub(super) const STOP_REQUEST: u32 = control::RX_BLOCK_MASK
    | control::TX_BLOCK_STOP_REQUEST_LOW_MASK
    | control::POWER_SAVE_TX_BLOCK_MASK
    | control::TX_BLOCK_STOP_REQUEST_HIGH_MASK;
const ADDRESS_VALID: u32 = address_high::RX_POLICY_ENABLE_MASK;

/// A receive policy's bits that `hal_mac_rx_set_policy` and
/// `hal_mac_set_rxq_policy` change, and those of the BSSID's high word.
const MANAGEMENT_UNCHECKED: u32 = policy::RECEIVE_MANAGEMENT_NOT_CHECK_BSSID_MASK;
const PASS_BEACON: u32 = policy::PASS_BEACON_MASK;
const DUMP_MANAGEMENT_UNCHECKED: u32 = policy::DUMP_MANAGEMENT_NOT_CHECK_BSSID_MASK;
const RECEIVE_UNICAST_CHECK: u32 = policy::RECEIVE_UNICAST_CHECK_BSSID_MASK;
const DUMP_UNICAST_CHECK: u32 = policy::DUMP_UNICAST_CHECK_BSSID_MASK;
const SOFT_AP: u32 = bssid_high::INTERFACE_IS_SOFT_AP_MASK;
const ADDRESS_CHECK: u32 = bssid_high::ADDRESS_CHECK_ENABLE_MASK;

/// The vendor's steps that ours leaves out, in the vendor's order, by the numbers of [`expected`]'s items.
pub(super) const GONE: [Gone; 36] = {
    const fn change(offset: Offset, clears: u32, sets: u32) -> Gone {
        Gone::Change {
            place: (MAC, offset),
            clears,
            sets,
        }
    }
    const MAC: Region = regions::wifi_mac::REGION;
    // The log's reads of what was just written (6).
    const A: Gone = Gone::Read((MAC, offset!(delay_primary::OFFSET)));
    const B: Gone = Gone::Read((MAC, offset!(delay_secondary::OFFSET)));
    const C: Gone = Gone::Read((MAC, offset!(ack_rate_table::OFFSET)));
    const D: Gone = Gone::Read((MAC, offset!(cts_rate_table::OFFSET)));
    let [limit_high, limit_low, window, offset, base] = word::RECEIVE_BUFFERS;
    let [radio, phy] = word::SHARED;
    [
        // The bank's mask zero, its causes cleared (2).
        Gone::Store {
            place: (MAC, words::INTERRUPT_ENABLE),
            value: 0,
        },
        Gone::Store {
            place: (MAC, words::INTERRUPT_CLEAR),
            value: u32::MAX,
        },
        A,
        A,
        B,
        B,
        A,
        C,
        C,
        C,
        C,
        C,
        C,
        C,
        D,
        D,
        D,
        D,
        D,
        D,
        D,
        // The radio's shared word (5).
        change(radio, radio_init_control::BITS_0_11_OPAQUE_MASK, 0x0f0),
        // `mac_rxbuf_init` (4): the limits, the window's high part, the buffer's offset, no base.
        change(limit_high, rx_descriptor_upper_limit::OFFSET_MASK, 0x7_ffff),
        change(limit_low, rx_descriptor_lower_limit::OFFSET_MASK, 0x4),
        change(
            window,
            rx_descriptor_high_window::ADDRESS_HIGH_MASK,
            0x2f00_0000,
        ),
        change(offset, word_007c_opaque::RX_CONTROL_BUFFER_OFFSET_MASK, 0),
        Gone::Store {
            place: (MAC, base),
            value: 0,
        },
        // `hal_init_bf`'s (6).
        Gone::Read((
            regions::wifi_bb::REGION,
            offset!(agc_init_high_control::OFFSET),
        )),
        // The second bank's one cause opened (3).
        change(words::SECOND_INTERRUPT_ENABLE, 0, COLOR_COLLISION),
        // The PHY's word (5).
        change(
            phy,
            channel_tx_offset_control::MINIMUM_POWER_LOW_MASK
                | channel_tx_offset_control::MINIMUM_POWER_HIGH_MASK,
            0x350,
        ),
        change(phy, 0, channel_tx_offset_control::BIT_17_OPAQUE_MASK),
        // The last of the three reads of a word that ours reads twice, and the log's at the end (6).
        Gone::Stays((MAC, word::READ_TWICE)),
        Gone::Stays((MAC, word::READ_TWICE)),
        Gone::Read((MAC, word::READ_TWICE)),
        Gone::Read((MAC, offset!(ofdma_tb_and_beamforming::OFFSET))),
        Gone::Read((MAC, offset!(beamforming::OFFSET))),
    ]
};

/// How ours differs from the vendor's `hal_init`, computed from the vendor's
/// steps:
///
/// 1. **The walker is off before the MAC is asked.** The vendor clears its enable
///    in `wifi_reset_mac`, before `hal_init`; ours has the reset of its own state.
///    SOURCE: `HW_WIFIMAC_RESET_SETS_WALKER_ENABLE_20261116`.
/// 2. **The core is held through the configuration**, its gates closed and its
///    stop asked for right after the ready bit, where the vendor writes the bank's
///    mask zero and clears its causes. A decision of ours; `Mac::hold` says
///    why. SOURCE: the architect's word, 2026-12-23;
///    `HW_WIFIMAC_WORDS_ABOUT_A_START_20261223`: nothing stands in the bank.
/// 3. **The bank opens behind the preparation**, once the core's gates are open, for the causes
///    that our handler serves: of the mask that the vendor stores at its end ours leaves out
///    [`WITHOUT_A_HANDLER`] and [`RECEIVE_SUCCESS`]. Before it both banks are closed and cleared.
///    SOURCE: the owner's word, 2026-12-24, for the causes;
///    `HW_WIFIMAC_INTERRUPT_CLEAR_AT_ONCE_20261225` for the clears.
///    **Of a receive bits 5 and 24 are open and its success is closed** ([`RECEIVE_SUCCESS`]). The vendor
///    opens the three and serves the success, which rises once more behind the answer, where the other
///    two have told of all. SOURCE: the owner's word, 2026-12-29;
///    `HW_WIFIMAC_RECEIVE_BY_5_AND_24_20261229`.
///    **The second bank stays closed**, where `hal_he_init` opens the BSS color's collision, which
///    would raise the first bank's source and enter a handler that does not know it. SOURCE: the
///    owner's word, 2026-12-24; `HW_WIFIMAC_SECOND_BANK_RAISES_THE_FIRST_S_SOURCE_20261225`.
/// 4. **The receive buffers' words** ([`word::RECEIVE_BUFFERS`]), all of
///    `mac_rxbuf_init`, are written by the ring's cold publication, whose BASE is a
///    descriptor and not zero. **The first two of them, the MAC's limits, are ours**: the
///    vendor's hold the whole of the chip's internal SRAM, from its fifth octet; ours the image's
///    whole DMA memory, by its link. SOURCE: the owner's word, 2026-12-26;
///    `HW_WIFIMAC_RX_LIMITS_HOLD_THE_WALKER_20261225`,
///    `HW_WIFIMAC_LIMITS_HOLD_THE_TRANSMISSION_20261226`,
///    `BLOB_LIBPP_RX_DESCRIPTOR_LIMITS_20261125`. No step of this pair shows it, for it publishes no
///    ring: the HAL's test of the whole start does
///    (`the_start_makes_each_operation_once_in_its_order`).
/// 5. **Two words shared with the PHY** ([`word::SHARED`]) are written by the
///    block's reset (`WifiOn::first_reset`), which clears them. SOURCE:
///    `HW_WIFIMAC_RESET_FOREIGN_WORDS_20261118`.
/// 6. **Reads whose value nothing takes are left out**: the log's, which print
///    the word just written, and `hal_init_bf`'s of the baseband's `0x128`, whose
///    value it drops, and the last of [`word::READ_TWICE`], after its last write.
///    SOURCE: the pinned `libpp.a`; the owner's word, 2026-12-24, for the two
///    that are not the log's.
/// 7. **The two interface addresses follow, and both contexts are closed.** The
///    vendor's `chip_enable` does it after `hal_init` (`wifi_set_rx_policy(0)`):
///    `hal_mac_set_addr` of each interface, `hal_mac_rx_set_policy` of each with
///    nothing admitted, and the station's two checks of a unicast frame's BSSID
///    off. Read and not run: the pair's function is `hal_init`, and these steps are
///    written here by the reading of `wifi_set_rx_policy`, `ic_set_rx_policy`,
///    `ic_set_rx_policy_ubssid_check` and `hal_mac_rx_set_policy`.
/// 8. **The powers are written once, behind the preparation and before the core opens**
///    ([`word::POWERS`]), the steps the vendor's own. The port tunes the channel between the two, and
///    a power is a channel's: what the domain permits there, and the PHY's cap. The vendor writes
///    them here and again behind its tuned channel (`chm_phy_change_channel`), so its first ones
///    are replaced before its MAC sends. SOURCE: `BLOB_LIBPP_MAC_CHANNEL_SWITCH`; the owner's word,
///    2026-12-26.
/// 9. **The wait for the ready edge has a bound.** The vendor's has none, and a MAC that does not
///    answer holds his start for good; ours fails its start with the cause. A step's bound is compared
///    only where both sides state one, so the steps are the same. This item comes from our decision.
/// 10. **One interrupt tells of eight units of a PPDU** ([`word::RECEIVE_CONTROL`], bits 15:8), where
///     the vendor stores one. SOURCE: the owner's word, 2026-12-28;
///     `HW_WIFIMAC_RX_UNITS_PER_INTERRUPT_20261228`.
/// 11. **Four of the vendor's six rules keep the last receive buffer** ([`KEPT_RULES`]): his 08 08 and his ICMP are left
///     out, the other four go to the first places in his order, their words his own, and each enable field has these four
///     and no other. His are for frames that nobody sends on a network of ours, and for a ping, which its sender's MAC
///     repeats and which had the one buffer before a beacon. SOURCE: the owner's word, 2026-12-30;
///     `HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230`.
/// 12. **The packet padding of HE is the start's**, 16 us of every constellation, behind the words of HE. The vendor's start does not
///     write it: his station does at each association, as its access point asks ([`super::he_packet_padding`]). The steps are those of
///     his leaf with that number. SOURCE: IEEE Std 802.11-2024, 27.3.13; the owner's word, 2027-01-01.
fn expected(fill: u32, vendor: &[Step]) -> Vec<Step> {
    let access = |step: &Step| match step {
        Step::Access(access) => Some(*access),
        _ => None,
    };
    let mac =
        |access: &RawAccess| (access.region == regions::wifi_mac::REGION).then_some(access.offset);
    // The vendor's one store of the bank's enable behind the first's zero.
    let mut mask = None;
    let mut powers = Vec::new();
    let mut steps: Vec<Step> = changed(words::RX_CONTROL, fill, fill & !WALKER_ENABLE).into();
    let mut handshake = 0_u8;
    let mut rules_on = OUR_RULES_ON.into_iter();
    // Ours is behind the vendor's last word of HE, before the rules of the last buffer.
    let mut padding = super::he_packet_padding::of_the_start().into_iter();
    for step in left_out(vendor, &GONE) {
        let Some(made) = access(&step) else {
            steps.push(step);
            continue;
        };
        // What ours took off before the vendor does: the walker's enable (1).
        let off = match mac(&made) {
            Some(words::RX_CONTROL) => WALKER_ENABLE,
            _ => 0,
        };
        let made = RawAccess {
            value: made.value & !off,
            ..made
        };
        let step = Step::Access(made);
        if mac(&made).is_some_and(|at| at == word::RULES_ON || rule_word(at).is_some()) {
            for (field, value) in padding.by_ref() {
                change(&mut steps, fill, word::HE_PACKET_PADDING, field, value);
            }
        }
        match (mac(&made), made.direction) {
            (Some(words::INTERRUPT_ENABLE), Direction::Write)
                if made.value == VENDORS_BANK && mask.is_none() =>
            {
                mask = Some(made.value);
            }
            (Some(offset), _) if word::POWERS.contains(&offset) => powers.push(step),
            // The vendor's own store of its one, and nothing before it: the word is not touched again.
            (Some(word::RECEIVE_CONTROL), Direction::Write)
                if made.value & UNITS == VENDORS_UNITS =>
            {
                steps.push(Step::Access(RawAccess {
                    value: made.value & !UNITS | OUR_UNITS,
                    ..made
                }));
            }
            // Ours turns its own on, in the vendor's two edges (11).
            (Some(word::RULES_ON), Direction::Read) => {}
            (Some(word::RULES_ON), Direction::Write) => {
                if let Some((field, value)) = rules_on.next() {
                    change(&mut steps, fill, word::RULES_ON, field, value);
                }
            }
            (Some(offset), Direction::Write) if rule_word(offset).is_some() => {
                if let Some(at) = rule_word(offset).and_then(moved) {
                    steps.push(accessed(at, Direction::Write, made.value));
                }
            }
            _ => steps.push(step),
        }
        // The request's read and write, and the answer.
        handshake = handshake.saturating_add(u8::from(mac(&made) == Some(words::COLD_HANDSHAKE)));
        if mac(&made) == Some(words::COLD_HANDSHAKE) && handshake == 3 {
            steps.extend(changed(word::GATES, fill, fill | GATES_CLOSED));
            steps.extend(changed(word::CONTROL, fill, fill | STOP_REQUEST));
        }
    }
    // The address goes low, high, neither word read, then valid.
    for ([low, high], address) in word::ADDRESSES.into_iter().zip([STATION, ACCESS_POINT]) {
        let [a, b, c, d, e, f] = address;
        let octets = u32::from_le_bytes([e, f, 0, 0]);
        steps.push(accessed(
            low,
            Direction::Write,
            u32::from_le_bytes([a, b, c, d]),
        ));
        steps.push(accessed(high, Direction::Write, octets));
        steps.extend(changed(high, octets, octets | ADDRESS_VALID));
    }
    // Then the station's context is closed, the access point's, and the
    // station's checks.
    let banks = word::POLICY.into_iter().zip(word::BSSID_HIGH);
    for (((policy, bssid), [_, address]), soft_ap) in banks.zip(word::ADDRESSES).zip([0, SOFT_AP]) {
        change(
            &mut steps,
            fill,
            policy,
            MANAGEMENT_UNCHECKED | PASS_BEACON,
            0,
        );
        change(&mut steps, fill, bssid, SOFT_AP, soft_ap);
        change(&mut steps, fill, policy, DUMP_MANAGEMENT_UNCHECKED, 0);
        change(&mut steps, fill, bssid, ADDRESS_CHECK, 0);
        change(&mut steps, fill, address, ADDRESS_VALID, 0);
    }
    let [station, _] = word::POLICY;
    change(&mut steps, fill, station, RECEIVE_UNICAST_CHECK, 0);
    change(&mut steps, fill, station, DUMP_UNICAST_CHECK, 0);
    steps.extend(powers);
    // The core opens, the banks close and are cleared, and the first opens.
    change(&mut steps, fill, word::GATES, GATES_CLOSED, 0);
    change(&mut steps, fill, words::INTERRUPT_ENABLE, u32::MAX, 0);
    change(
        &mut steps,
        fill,
        words::SECOND_INTERRUPT_ENABLE,
        COLOR_COLLISION,
        0,
    );
    steps.push(accessed(words::INTERRUPT_RAW, Direction::Read, fill));
    steps.push(accessed(words::INTERRUPT_CLEAR, Direction::Write, fill));
    steps.push(accessed(
        words::SECOND_INTERRUPT_CLEAR,
        Direction::Write,
        COLOR_COLLISION,
    ));
    change(
        &mut steps,
        fill,
        words::INTERRUPT_ENABLE,
        u32::MAX,
        mask.unwrap_or(0) & !WITHOUT_A_HANDLER & !RECEIVE_SUCCESS,
    );
    steps
}

/// The BSS color's collision, the second bank's one named cause.
pub(super) const COLOR_COLLISION: u32 = interrupt_1_enable::BSS_COLOR_COLLISION_ENABLE_MASK;

/// The causes that the vendor opens at the end of his start.
pub(super) const VENDORS_BANK: u32 = 0x19a8_49e0;

/// The causes of the first bank that no handler of ours serves: bits 6, 11, 23, 27 and 28.
const WITHOUT_A_HANDLER: u32 = enable::BIT_6_OPAQUE_MASK
    | enable::WATCHDOG_MASK
    | enable::BIT_23_OPAQUE_MASK
    | enable::WDEV_TIMER_0_MASK
    | enable::WDEV_TIMER_1_MASK;

/// A receive's success: bit 14.
const RECEIVE_SUCCESS: u32 = enable::RX_SUCCESS_MASK;

/// The units of one interrupt in the receive control, as the vendor stores them and as ours does.
const UNITS: u32 = rx_csi_control::RX_UNITS_PER_INTERRUPT_MASK;
const VENDORS_UNITS: u32 = 1 << rx_csi_control::RX_UNITS_PER_INTERRUPT_START;
const OUR_UNITS: u32 = 8 << rx_csi_control::RX_UNITS_PER_INTERRUPT_START;

/// The vendor's rules of the last receive buffer that ours keeps, each at the place of its order here: ARP, EAPOL and
/// DHCP both ways.
const KEPT_RULES: [usize; 4] = [0, 2, 3, 4];
/// The two fields that turn the rules on, the higher first, each whole, with the first four rules on.
const OUR_RULES_ON: [(u32, u32); 2] = [
    (
        last_rx_buffer_control::RULES_ON_HIGH_MASK,
        0b111_1000 << last_rx_buffer_control::RULES_ON_HIGH_START,
    ),
    (
        last_rx_buffer_control::RULES_ON_LOW_MASK,
        0b111_1000 << last_rx_buffer_control::RULES_ON_LOW_START,
    ),
];

/// Which rule's word lies at `offset`, and which of its three.
fn rule_word(offset: Offset) -> Option<(usize, usize)> {
    word::RULES
        .iter()
        .enumerate()
        .find_map(|(rule, words)| Some((rule, words.iter().position(|at| *at == offset)?)))
}

/// Where ours has the word of the vendor's rule, if it keeps the rule.
fn moved((rule, word): (usize, usize)) -> Option<Offset> {
    let place = KEPT_RULES.iter().position(|kept| *kept == rule)?;
    word::RULES.get(place)?.get(word).copied()
}

/// Append the change of `bits` of the word at `offset` to `value`, over what the
/// steps so far left in it.
fn change(steps: &mut Vec<Step>, fill: u32, offset: Offset, bits: u32, value: u32) {
    let held = steps.iter().rev().find_map(|step| match step {
        Step::Access(access)
            if (access.region, access.offset, access.direction)
                == (regions::wifi_mac::REGION, offset, Direction::Write) =>
        {
            Some(access.value)
        }
        _ => None,
    });
    let held = held.unwrap_or(fill);
    steps.extend(changed(offset, held, held & !bits | value));
}

/// The two accesses that change the MAC's word at `offset` from `read` to
/// `written`.
fn changed(offset: Offset, read: u32, written: u32) -> [Step; 2] {
    [(Direction::Read, read), (Direction::Write, written)]
        .map(|(direction, value)| accessed(offset, direction, value))
}

/// One access of the MAC's word at `offset`.
const fn accessed(offset: Offset, direction: Direction, value: u32) -> Step {
    const REGION: Region = regions::wifi_mac::REGION;
    Step::Access(RawAccess {
        region: REGION,
        offset,
        width: Width::Word,
        direction,
        value,
    })
}
