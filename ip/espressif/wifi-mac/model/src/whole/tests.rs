//! The MAC's reset over every device of it: what each held is gone, by the journal's telling.

use oer_ip_espressif_wifi_mac_block::{
    MacTxQueueIndex,
    registers::{
        cold_handshake_control, control, control_n, enable, layouts::WifiRxDmaDescriptorControl,
        raw, rx_control, rx_descriptor_base, rx_last_descriptor, rx_next_descriptor, status,
    },
};
use oer_portable_machine_model::{
    BlockFacts, BlockWords, JournalLog, OneBlock, Read, Width, Write, offset,
};
use oer_portable_memory_dma::arena::Refused;
use oer_portable_values_address_space::{Address, Offset};
use oer_portable_values_bounded::bits::U16;

use super::*;
use crate::{Air, Fate, transmit::QueueIs};

/// One armed descriptor that links to itself, its buffer of 128 octets.
struct Endless;

const DESCRIPTOR: u32 = 0x100;

impl Reached for Endless {
    fn descriptor(&self, at: u32) -> Option<(WifiRxDmaDescriptorControl, u32)> {
        let armed = WifiRxDmaDescriptorControl::ZERO
            .with_size(U16::constant::<128>())
            .with_owner();
        (at == DESCRIPTOR).then_some((armed, DESCRIPTOR))
    }
    fn complete(&self, _: u32, _: &[u8], _: WifiRxDmaDescriptorControl) -> Result<(), Refused> {
        Ok(())
    }
}

/// The MAC's block, whose reset is a write of any word of [`line`]'s.
struct Line(OneBlock);

fn block(name: &'static str, base: u32) -> Region {
    let bytes = offset!(oer_ip_espressif_wifi_mac_block::registers::SIZE);
    Region::new(name, Address::new(base), bytes).expect("the block's region")
}

static MAC: std::sync::LazyLock<[Region; 1]> =
    std::sync::LazyLock::new(|| [block("WIFI_MAC", 0x1_0000)]);

fn mac() -> Region {
    MAC[0]
}

fn line() -> Region {
    block("THE_LINE", 0x2_0000)
}

impl Answers for Line {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        self.0.facts(region)
    }
    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}
    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
    fn resets(&self, write: &Write) -> &'static [Region] {
        match write.region == line() {
            true => &*MAC,
            false => &[],
        }
    }
    /// SOURCE: `HW_WIFIMAC_RESET_RING_MEMORY_UNTOUCHED_20261223`: what the words read behind the pulse.
    fn reset(&self, _: Region, block: &mut BlockWords<'_>) {
        block.fill(0);
        block.set(offset!(rx_control::OFFSET), 0x8005_b000);
        block.set(offset!(rx_descriptor_base::OFFSET), 0x0080_0000);
    }
}

type Log = JournalLog<Mac<Endless, Line>>;

fn write(log: &Log, region: Region, offset: Offset, value: u32) {
    // The memory is made at the first write.
    let _made = log.block(region, 0);
    let at = region.base().checked_add(offset).expect("inside");
    let (block, offset) = log.block_at(at).expect("it stands");
    log.write_at(block, offset, Width::Word, value);
}

fn read(log: &Log, offset: Offset) -> u32 {
    let at = mac().base().checked_add(offset).expect("inside");
    let (block, offset) = log.block_at(at).expect("it stands");
    log.read_at(block, offset, Width::Word)
}

const CONTROL: Offset = offset!(control::OFFSET);
const HANDSHAKE: Offset = offset!(cold_handshake_control::OFFSET);
const RX_CONTROL: Offset = offset!(rx_control::OFFSET);
const RX_BASE: Offset = offset!(rx_descriptor_base::OFFSET);

/// `queue`'s control word.
fn queue_control(queue: MacTxQueueIndex) -> Offset {
    let bank = queue.bank().get();
    Offset::of_usize(control_n::OFFSET + control_n::STRIDE * bank).expect("inside")
}

/// A MAC that runs: its edge came, its walker stored a frame, a cause stands enabled, a chain of
/// one queue is on the air, and a stop was asked for that it does not follow.
fn runs() -> (Log, MacTxQueueIndex) {
    let log = Log::new(Mac::at_reset(
        mac(),
        Endless,
        BusyFor::Ever,
        Unrecorded::ZERO,
        Line(OneBlock(&oer_ip_espressif_testing_words::WIFI_MAC)),
    ));
    let [queue, ..] = MacTxQueueIndex::ALL;
    write(&log, mac(), HANDSHAKE, cold_handshake_control::REQUEST_MASK);
    write(&log, mac(), RX_BASE, DESCRIPTOR);
    write(&log, mac(), RX_CONTROL, rx_control::WALKER_ENABLE_MASK);
    write(&log, mac(), offset!(enable::OFFSET), 1);
    write(
        &log,
        mac(),
        queue_control(queue),
        control_n::ENABLE_MASK | control_n::VALID_MASK,
    );
    write(&log, mac(), CONTROL, control::RX_BLOCK_MASK);
    let devices = log.answers();
    assert_eq!(
        devices.receiver().air(&[1; 100], Air::Addressed),
        Fate::Stored
    );
    devices.interrupts().raise(1);
    devices.take_on_air(queue);
    devices.time_out(queue);
    (log, queue)
}

#[test]
fn a_reset_ends_what_each_device_held() {
    let (log, queue) = runs();
    let devices = log.answers();
    let ready = |log: &Log| read(log, HANDSHAKE) & cold_handshake_control::READY_MASK != 0;
    let busy = |log: &Log| read(log, CONTROL) & control::ACTIVE_STATE_MASK != 0;
    assert!(ready(&log) && busy(&log) && devices.interrupts().is_up());
    assert_eq!(devices.is(queue), QueueIs::OnAir);
    assert_ne!(read(&log, offset!(rx_last_descriptor::OFFSET)), 0);

    write(&log, line(), Offset::WORD, 1);

    assert!(!ready(&log), "no start was asked for since");
    assert!(!busy(&log), "nor a stop");
    for word in [
        offset!(raw::OFFSET),
        offset!(status::OFFSET),
        offset!(rx_last_descriptor::OFFSET),
        offset!(rx_next_descriptor::OFFSET),
    ] {
        assert_eq!(read(&log, word), 0, "{word:?}");
    }
    devices.interrupts().raise(1);
    assert!(!devices.interrupts().is_up(), "nothing is enabled");
    assert_eq!(devices.is(queue), QueueIs::Idle);
    assert_eq!(
        read(&log, queue_control(queue)) & (control_n::ENABLE_MASK | control_n::VALID_MASK),
        0
    );
}

/// The enable that the reset leaves set starts nothing: a walker whose BASE is given and whose enable is
/// stored again as it stands receives no frame, and one that is disabled first does.
#[test]
fn a_walker_goes_on_behind_a_reset_only_if_it_is_disabled_first() {
    for disabled in [false, true] {
        let (log, _) = runs();
        write(&log, line(), Offset::WORD, 1);
        let walker = log.answers().receiver();
        assert_ne!(
            read(&log, RX_CONTROL) & rx_control::WALKER_ENABLE_MASK,
            0,
            "as the pulse leaves it"
        );
        assert_eq!(walker.air(&[1; 100], Air::Addressed), Fate::Lost);
        if disabled {
            write(&log, mac(), RX_CONTROL, 0);
        }
        write(&log, mac(), RX_BASE, DESCRIPTOR);
        write(&log, mac(), RX_CONTROL, rx_control::WALKER_ENABLE_MASK);
        let fate = match disabled {
            true => Fate::Stored,
            false => Fate::Lost,
        };
        assert_eq!(walker.air(&[1; 100], Air::Addressed), fate);
    }
}
