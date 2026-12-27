//! The pair of `hal_mac_tx_config_edca`: what a chain contends with, written into its queue's word
//! as it starts, against ours (`TxQueues::configure_edca`).
//!
//! **The vendor has one set a queue for the whole radio** (`our_instances`, 56 octets each), which a
//! station that joins fills with what its access point announces, and nothing else writes: a frame of
//! the access point's own interface goes by it too. SOURCE: `libpp[lmac.o]::lmacSetAcParam`, whose one way
//! in is `libnet80211[ieee80211_proto.o]::ieee80211_wme_updateparams`; Blobray `callers` of it, `esp32-wifi-lib`
//! f856b5db. That it is so is read and not run: the pair gives the function the queue's structure as a
//! station's join leaves it.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Reg, Segment};
use oer_ip_espressif_wifi_mac_block::registers::{config, dictionaries::Interface};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_ip_espressif_wifi_mac_block::{MacAifsn, MacBackoff, MacTxQueueIndex};
use oer_portable_machine_model::{Direction, JournalLog, offset};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::bits::{U8, U16};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::{Devices, Made, Pair, Start, Step, Structures, structure};

/// Whose frame starts on the queue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Of(Interface);

const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Two;
/// What the station's network announced for the queue's category, and a backoff drawn from its window.
const ANNOUNCED: (U8<4>, U16<10>) = (U8::constant::<7>(), U16::constant::<0x155>());
/// The access point's own set for it, and a backoff drawn from that one.
const OWN: (U8<4>, U16<10>) = (U8::constant::<3>(), U16::constant::<0x00a>());

const INSTANCE: Address<Space> = Address::new(0xfffd_0000);
const FRAME: Address<Space> = Address::new(0xfffd_1000);
const FLAGS: Address<Space> = Address::new(0xfffd_2000);

/// The pair.
pub const PAIR: Pair<Of> = Pair {
    name: "interface-edca",
    vendor: "hal_mac_tx_config_edca",
    ours: "oer_ip_espressif_wifi_mac_block::transmit::TxQueues::configure_edca",
    start: Start::Mac,
    first: None,
    arguments: |_| vec![(Reg::A0, INSTANCE.get())],
    structures: Some(Structures {
        given,
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[Of(Interface::Station), Of(Interface::AccessPoint)],
    fill: u32::MAX,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &["an access point's frame contends by its own set, not by the station's"],
    expected: super::Expected::Case(expected),
};

/// The queue's structure as the station's join left it, and the frame whose flags name the interface:
/// the frame at +0, the queue at +4, the AIFSN at +5, the backoff at +6; the flags at the frame's
/// +52, the interface in bits 19:18 of their word at +16.
fn given(Of(interface): Of) -> Vec<Segment> {
    let (aifsn, backoff) = ANNOUNCED;
    vec![
        structure(
            INSTANCE,
            &[
                (0, &FRAME.get().to_le_bytes()),
                (4, &[QUEUE as u8, aifsn.get()]),
                (6, &backoff.get().to_le_bytes()),
            ],
        ),
        structure(FRAME, &[(52, &FLAGS.get().to_le_bytes())]),
        structure(FLAGS, &[(16, &((interface as u32) << 18).to_le_bytes())]),
    ]
}

/// The set that ours contends by for a frame of `interface`.
const fn ours(interface: Interface) -> (U8<4>, U16<10>) {
    match interface {
        Interface::AccessPoint => OWN,
        _ => ANNOUNCED,
    }
}

fn run_ours<'c>(
    Of(interface): Of,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let (aifsn, backoff) = ours(interface);
    with_open(log, memories.wifi_mac(), |mac| {
        mac.transmit::<oer_soc_espressif_esp32s31_hal::layouts::DmaWindow>()
            .configure_edca(
                QUEUE,
                MacAifsn::slots(aifsn),
                MacBackoff::slots(backoff),
                interface,
            );
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// The queue's configuration word: queue two has element five.
const CONFIG: Offset = offset!(config::OFFSET + 5 * config::STRIDE);

/// How ours differs from the vendor's, computed from the vendor's steps:
///
/// **An access point's frame contends by its own set.** In each step on the queue's word the two
/// fields hold the access point's numbers from the store that writes each on. For a station's frame
/// nothing differs. SOURCE: the owner's word, 2026-12-22; IEEE Std 802.11-2024, 10.2.3.2: the
/// parameters are dot11QAPEDCATable's at the AP and dot11EDCATable's at the non-AP STA.
fn expected(Of(interface): Of, vendor: &[Step]) -> Vec<Step> {
    let (aifsn, backoff) = ours(interface);
    let fields = [
        (config::AIFSN_MASK, u32::from(aifsn.get())),
        (config::CONTENTION_WINDOW_MASK, u32::from(backoff.get())),
    ];
    let mut stores = 0_usize;
    vendor
        .iter()
        .map(|step| match *step {
            Step::Access(mut access)
                if access.region == regions::wifi_mac::REGION && access.offset == CONFIG =>
            {
                if access.direction == Direction::Write {
                    stores = stores.saturating_add(1);
                }
                for (mask, value) in fields.iter().take(stores) {
                    access.value = access.value & !mask | value << mask.trailing_zeros();
                }
                Step::Access(access)
            }
            step => step,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use oer_portable_machine_model::{Access, Width};

    use super::*;

    /// Each field is ours from its own store on, the interface and the reads before it the vendor's.
    #[test]
    fn a_field_is_the_access_point_s_from_its_store_on() {
        let step = |direction, value| {
            Step::Access(Access {
                region: regions::wifi_mac::REGION,
                offset: CONFIG,
                width: Width::Word,
                direction,
                value,
            })
        };
        let (read, write) = (Direction::Read, Direction::Write);
        let vendor = [
            step(read, 0),
            step(write, 0x0700_0000),
            step(read, 0x0700_0000),
            step(write, 0x0715_5000),
        ];
        assert_eq!(expected(Of(Interface::Station), &vendor), vendor);
        assert_eq!(
            expected(Of(Interface::AccessPoint), &vendor),
            [
                step(read, 0),
                step(write, 0x0300_0000),
                step(read, 0x0300_0000),
                step(write, 0x0300_a000),
            ]
        );
    }
}
