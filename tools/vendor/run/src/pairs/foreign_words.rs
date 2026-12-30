//! The pair of the words of the MAC's block that its reset clears and others own: what the vendor's
//! `hal_init` does to them and to the baseband's word that it reads, against what ours does behind the
//! reset (`WifiOn::first_reset`).
//!
//! Of `hal_init` only these three words are compared ([`WORDS`]); the rest is the pair `mac-start`'s. Of
//! ours the reset's pulse is left out: the vendor's is no function of the library.

use core::pin::pin;
use core::task::{Context, Poll, Waker};
use oer_ip_espressif_wifi_bb_block::registers::agc_init_high_control;
use oer_ip_espressif_wifi_mac_block::registers::{channel_tx_offset_control, radio_init_control};
use oer_portable_machine_model::offset;

use oer_analysis_journal_run::planes::Mark;
use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_portable_machine_model::{Direction, Entry, JournalLog, RawAccess, Region};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::hooked::{below, wifi_off};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{hooked::registers, registers::PhyRegisters};
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::mac_start::{OPERATING_SYSTEM, operating_system};
use super::{Devices, Made, Pair, Start, Step, Structures};

/// `CHANNEL_TX_OFFSET_CONTROL`: the channel's nibble, the least power of a transmission and bit 17.
const CHANNEL: Offset = offset!(channel_tx_offset_control::OFFSET);
/// `RADIO_INIT_CONTROL`.
const INIT: Offset = offset!(radio_init_control::OFFSET);
const WORDS: [(Region, Offset); 3] = [
    (regions::wifi_mac::REGION, CHANNEL),
    (regions::wifi_mac::REGION, INIT),
    (
        regions::wifi_bb::REGION,
        offset!(agc_init_high_control::OFFSET),
    ),
];
/// The channel's nibble.
const NIBBLE: u32 = channel_tx_offset_control::PRIMARY_20_CHANNEL_OFFSET_MASK;

/// The pair, a case a width of the tuned channel.
pub const PAIR: Pair<PhyChannelWidth> = Pair {
    name: "foreign-words",
    vendor: "hal_init",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::WifiOn::first_reset",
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
    cases: &[
        PhyChannelWidth::Mhz20,
        PhyChannelWidth::Mhz40SecondaryAbove,
        PhyChannelWidth::Mhz40SecondaryBelow,
    ],
    starts: super::mac_start::PAIR.starts,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["the channel's nibble is written first, behind each reset"],
    expected: super::Expected::Case(expected),
};

fn run_ours<'c>(
    width: PhyChannelWidth,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let wifi = wifi_off(log);
    let mut below = below(log, registers(log), PhyRegisters::write_back_in_the_mac);
    {
        let on = pin!(wifi.on(&mut below, async |on, mac| {
            let begins = log.entries().len();
            let mac = on.first_reset(mac, width);
            (mac.into(), begins..log.entries().len())
        }));
        let Poll::Ready((_off, made)) = on.poll(&mut Context::from_waker(Waker::noop())) else {
            return Err("the reset waits".to_owned());
        };
        // The pulse is before the first word of the block.
        let entries = log.entries();
        let pulse = entries
            .get(made.clone())
            .unwrap_or_default()
            .iter()
            .take_while(|entry| {
                !matches!(entry, Entry::Access(access) if access.region == regions::wifi_mac::REGION)
            })
            .count();
        Ok(Made {
            begins: made.start.saturating_add(pulse),
            entries: made.end,
            left: Vec::new(),
        })
    }
}

/// How ours differs from the vendor's steps on [`WORDS`]: **the channel's nibble is written first**,
/// one change more. It is the PHY's, written as a channel is tuned; ours is tuned already when the
/// block is reset, which clears it. So the word's later steps hold the nibble of `width`. SOURCE:
/// `HW_WIFIMAC_RESET_FOREIGN_WORDS_20261118`; the ROM's `phy_bb_cbw_chan_cfg` for the widths.
fn expected(width: PhyChannelWidth, vendor: &[Step]) -> Vec<Step> {
    let nibble = match width {
        PhyChannelWidth::Mhz20 | PhyChannelWidth::Mhz40SecondaryAbove => 0,
        PhyChannelWidth::Mhz40SecondaryBelow => 1,
    };
    let of_the_words: Vec<RawAccess> = vendor
        .iter()
        .filter_map(|step| match step {
            Step::Access(access) if WORDS.contains(&(access.region, access.offset)) => {
                Some(*access)
            }
            _ => None,
        })
        .collect();
    let with_nibble = |access: RawAccess| RawAccess {
        value: access.value & !NIBBLE | nibble,
        ..access
    };
    let found = of_the_words
        .iter()
        .find(|access| (access.region, access.offset) == (regions::wifi_mac::REGION, CHANNEL));
    let first = found.map(|found| {
        [
            *found,
            RawAccess {
                direction: Direction::Write,
                ..with_nibble(*found)
            },
        ]
    });
    first
        .into_iter()
        .flatten()
        .chain(of_the_words.iter().map(|access| {
            if (access.region, access.offset) == (regions::wifi_mac::REGION, CHANNEL) {
                with_nibble(*access)
            } else {
                *access
            }
        }))
        .map(Step::Access)
        .collect()
}
