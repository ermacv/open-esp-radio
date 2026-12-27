//! The pair of `systimer_hal_set_alarm_target`: the ROM's load of a comparator of the system
//! timer against ours, `Target0`'s `AlarmTarget::load`.
//!
//! What follows our load is the driver's (`arm`): it reads the counter, which tells what a
//! comparator that was never switched off does not raise.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Contents, Memory, Reg, Segment};
use oer_ip_espressif_systimer_access_order::{AlarmTarget as _, Count};
use oer_ip_espressif_systimer_block::{Target0, registers};
use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Access, Direction, JournalLog};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions::systimer::REGION;

use super::{Devices, Made, Pair, Start, Step, Structures};

/// A target, in the counter's steps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct At(u64);

/// The pair.
pub const PAIR: Pair<At> = Pair {
    name: "systimer-target",
    vendor: "systimer_hal_set_alarm_target",
    ours: "oer_ip_espressif_systimer_block::Target0::load",
    start: Start::Rom,
    first: None,
    arguments,
    structures: Some(Structures {
        given,
        left: |_: &Memory| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &[At(0x1234_5678), At(0x000a_bcde_1234_5678)],
    // The comparator enabled, as our start leaves it, and every other bit set: what a store
    // must keep shows.
    fill: FILL,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &[
        "the comparator is not switched off around its load",
        "the target's words are read, and their bits without a field kept",
    ],
    expected: super::Expected::Case(expected),
};

const FILL: u32 = u32::MAX;

/// The vendor's context (`systimer_hal_context_t`): the block, then the two functions that
/// make steps of a time and a time of steps. They are ESP-IDF's to give, and here each gives
/// back what it takes, so that the target of a case is in steps on both sides.
/// SOURCE: ESP-IDF 4d80c1b2 `esp_hal_systimer/include/hal/systimer_hal.h`.
const CONTEXT: Address<Space> = Address::new(0xfffc_0000);
const SAME: Address<Space> = Address::new(0xfffb_0000);

fn given(_: At) -> Vec<Segment> {
    let context = [REGION.base().get(), SAME.get(), SAME.get()]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    vec![
        Segment::new(CONTEXT, Contents::ReadOnly(context)),
        // `ret`: a value of 64 bits is taken and given in `a0` and `a1`.
        Segment::new(SAME, Contents::Code(0x8082_u32.to_le_bytes().to_vec())),
    ]
}

/// The context, comparator 0, and the time in two registers.
fn arguments(At(at): At) -> Vec<(Reg, u32)> {
    let [low, high] = [at, at >> 32].map(|word| u32::try_from(word & 0xffff_ffff).unwrap_or(0));
    vec![
        (Reg::A0, CONTEXT.get()),
        (Reg::A1, 0),
        (Reg::A2, low),
        (Reg::A3, high),
    ]
}

fn run_ours<'c>(
    At(at): At,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    _: RadioMemories,
) -> Result<Made, String> {
    let (memory, _) = log
        .block_at(REGION.base())
        .ok_or("the journal has no system timer")?;
    let words = Block::hooked(log, memory).map_err(|error| format!("{error:?}"))?;
    Target0::new(registers::Target0::new(words)).load(Count::new(at));
    Ok(Made::accesses(log))
}

/// `CONF`, whose bit 24 is comparator 0's enable, and the two words of its target, whose high
/// one has a field of 20 bits.
/// SOURCE: ESP-IDF 4d80c1b2 `systimer_reg.h`, `SYSTIMER_CONF_REG`, `SYSTIMER_TARGET0_HI_REG`,
/// `SYSTIMER_TARGET0_LO_REG`.
const CONF: Offset = Offset::new(0);
const TARGET_HIGH: Offset = Offset::new(0x1c);
const TARGET_LOW: Offset = Offset::new(0x20);
const HIGH_BITS: u32 = 0x000f_ffff;

/// How ours differs from the vendor's `systimer_hal_set_alarm_target`, computed from the
/// vendor's steps: the vendor's, but
///
/// 1. **the comparator is not switched off around its load.** Its enable lies in `CONF`,
///    whose other enables are the other comparators', which another hart loads. The vendor's
///    accesses of that word are dropped. SOURCE: `HW33_S31_SYSTIMER_LOAD_20261123`: a target
///    loaded over a standing one of an enabled comparator takes its place, and what the
///    comparator raises beside it is harmless to who looks at the time.
/// 2. **the target's words are read, and their bits without a field kept.** The vendor stores
///    each whole, zeros above the high word's field. Ours keeps what it has no name for, as
///    every word of the register model that no policy names whole.
fn expected(_: At, vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .flat_map(|step| {
            let Step::Access(access) = *step else {
                return vec![*step];
            };
            let bits = match access.offset {
                _ if access.region != REGION => return vec![*step],
                CONF => return Vec::new(),
                TARGET_HIGH => HIGH_BITS,
                TARGET_LOW => u32::MAX,
                _ => return vec![*step],
            };
            let read = Step::Access(Access {
                direction: Direction::Read,
                value: FILL,
                ..access
            });
            let written = Step::Access(Access {
                value: access.value | (FILL & !bits),
                ..access
            });
            vec![read, written]
        })
        .collect()
}
