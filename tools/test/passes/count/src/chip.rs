//! What the program over the chip's own port finds behind the evaluator's bus: the device models of
//! the driver's tests at the chip's addresses, and the memory that the MAC reaches.
//!
//! That memory is the bus's and not the machine's own: the models reach it in the middle of a store
//! to a register, where the machine is not theirs to ask.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use oer_analysis_riscv_decode::Width;
use oer_analysis_riscv_execute::{Bus, Called, Loaded, Reg, Registers, Repeat, Stored};
use oer_ip_espressif_wifi_mac_block::receive::FRAME_AT;
use oer_ip_espressif_wifi_mac_block::registers::layouts::WifiRxDmaDescriptorControl as Control;
use oer_ip_espressif_wifi_mac_block::registers::status;
use oer_ip_espressif_wifi_mac_model::Mac;
use oer_ip_espressif_wifi_mac_model::activity::{BusyFor, IDLE_BEHIND_A_STOP};
use oer_ip_espressif_wifi_mac_model::transmit::{Captured, Unrecorded};
use oer_ip_espressif_wifi_mac_model::walker::Reached;
use oer_ip_espressif_wifi_mac_model::{Air, Fate};
use oer_portable_machine_mmio::LayoutWord as _;
use oer_portable_machine_model::{JournalLog, Width as Journal};
use oer_portable_memory_dma::arena::Refused;
use oer_portable_values_bounded::bits::{U16, U32};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;

use oer_tools_test_passes_told as told;

use crate::count::Seen;
use crate::image::{At, Image};
use crate::played::Played;
use crate::radio::Play;

/// The memory that the MAC reaches.
pub(crate) struct Dma {
    base: u32,
    octets: RefCell<Vec<u8>>,
}

impl Dma {
    pub(crate) fn new(base: u32, octets: Vec<u8>) -> Self {
        Self {
            base,
            octets: RefCell::new(octets),
        }
    }

    fn inside(&self, at: u32, octets: usize) -> Option<core::ops::Range<usize>> {
        let from = usize::try_from(at.checked_sub(self.base)?).ok()?;
        let to = from.checked_add(octets)?;
        (to <= self.octets.borrow().len()).then_some(from..to)
    }

    fn load(&self, at: u32, octets: usize) -> Option<u32> {
        let within = self.inside(at, octets)?;
        let memory = self.octets.borrow();
        let of = memory.get(within)?.iter().rev();
        Some(of.fold(0, |word, octet| word << 8 | u32::from(*octet)))
    }

    /// The descriptor whose address has the low bits `low`.
    fn descriptor_at(&self, low: u32) -> u32 {
        (self.base & !0xf_ffff) | (low & 0xf_ffff)
    }

    /// The descriptors of the chain that begins at `head`, one a frame, up to the one that names no next.
    fn chain(&self, head: u32) -> impl Iterator<Item = u32> {
        let next = |at: &u32| {
            let next = self.load(at.checked_add(8)?, 4)?;
            (next & 0xf_ffff != 0).then(|| self.descriptor_at(next))
        };
        let chain = core::iter::successors(Some(self.descriptor_at(head)), next);
        // No chain is longer than the window of an agreement.
        chain.take(u64::BITS as usize)
    }

    /// The frames of the chain that begins at `head`.
    fn frames(&self, head: u32) -> u32 {
        let counted = self.chain(head).zip(1..).last();
        counted.map_or(0, |(_, count)| count)
    }

    /// The octets of each frame of the chain that begins at `head`, up to the end of the memory where it lies in the last of it:
    /// what of them is the frame says the frame. One that lies nowhere is without any.
    fn sent(&self, head: u32) -> Vec<Vec<u8>> {
        let memory = self.octets.borrow();
        let frame = |at: u32| {
            let from = self.load(at.checked_add(4)?, 4)?.checked_add(MPDU_AT)?;
            let from = self.inside(from, 1)?.start;
            let to = from.saturating_add(LONGEST).min(memory.len());
            Some(memory.get(from..to)?.to_vec())
        };
        let chain = self.chain(head);
        chain.map(|at| frame(at).unwrap_or_default()).collect()
    }

    fn store(&self, at: u32, octets: &[u8]) -> Option<()> {
        let within = self.inside(at, octets.len())?;
        self.octets
            .borrow_mut()
            .get_mut(within)?
            .copy_from_slice(octets);
        Some(())
    }
}

/// The bits of `word` that `field`, a control word with that field alone at its greatest, says.
fn of_field(word: u32, field: Control) -> u32 {
    let mask = field.word();
    (word & mask) >> mask.trailing_zeros()
}

/// A field's greatest value, of a field of fewer bits than sixteen.
const fn low_half(most: u32) -> u16 {
    let [a, b, _, _] = most.to_le_bytes();
    u16::from_le_bytes([a, b])
}

const DESCRIPTOR: usize = 12;

impl Reached for Dma {
    fn descriptor(&self, at: u32) -> Option<(Control, u32)> {
        self.inside(at, DESCRIPTOR)?;
        let word = self.load(at, 4)?;
        let next = self.load(at.checked_add(8)?, 4)?;
        let field = |of: Control| of_field(word, of);
        let narrow = |value: u32| {
            u16::try_from(value)
                .ok()
                .and_then(|value| U16::new(value).ok())
        };
        let control = Control::ZERO
            .with_size(narrow(field(
                Control::ZERO.with_size_constant::<{ low_half(Control::SIZE_MAX) }>(),
            ))?)
            .with_length(narrow(field(
                Control::ZERO.with_length_constant::<{ low_half(Control::LENGTH_MAX) }>(),
            ))?);
        let control = match field(Control::ZERO.with_owner_assigned(true)) {
            0 => control,
            _ => control.with_owner_assigned(true),
        };
        let control = match field(Control::ZERO.with_rx_done()) {
            0 => control,
            _ => control.with_rx_done(),
        };
        Some((control, next))
    }

    fn complete(&self, at: u32, octets: &[u8], control: Control) -> Result<(), Refused> {
        let buffer = at
            .checked_add(4)
            .and_then(|at| self.load(at, 4))
            .ok_or(Refused::Outside)?;
        self.store(buffer, octets).ok_or(Refused::Outside)?;
        self.store(at, &control.word().to_le_bytes())
            .ok_or(Refused::Outside)
    }
}

/// Where a transmitted frame begins behind its descriptor's address: behind the entry that the hardware reads.
const MPDU_AT: u32 = 8;
/// The octets of a frame with an Ethernet's packet, and no fewer.
const LONGEST: usize = 1_600;
/// Sequence Control in a header of three addresses.
///
/// SOURCE: IEEE Std 802.11-2024, 9.3.2.1.
const SEQUENCE_CONTROL: u32 = 22;

type Log = JournalLog<Mac<Rc<Dma>, FromFacts>>;

/// Nothing here answers a trigger, and no case reads an answer's level.
const NOTHING_ELSE: Unrecorded = Unrecorded {
    in_flow: U32::ZERO,
    address: 0,
    information: 0,
    primary: 0,
    alternate: 0,
    aux_c: 0,
    control: 0,
};

/// The bus of the chip's program.
pub(crate) struct Chip<'a> {
    pub(crate) log: Log,
    dma: Rc<Dma>,
    /// The accesses of registers since the count began, loads and stores.
    pub(crate) accesses: [Cell<u64>; 2],
    seen: &'a Seen,
    mark: u32,
    /// The function that asks for the case, and the case.
    chosen: (Option<u32>, u32),
    /// The function that asks what the air ended.
    aired: Option<u32>,
    pauses: Vec<u32>,
    /// The functions by which the application of a scenario asks, and says something.
    told: Option<u32>,
    fact: Option<u32>,
    played: Option<Played>,
    cycles: u32,
}

impl<'a> Chip<'a> {
    pub(crate) fn new(
        image: &Image,
        chosen: (Option<u32>, u32),
        aired: Option<u32>,
        play: Option<Arc<Play>>,
        seen: &'a Seen,
    ) -> Self {
        let dma = Rc::new(image.dma());
        let busy = BusyFor::Time(IDLE_BEHIND_A_STOP);
        let log = Log::new(Mac::at_reset(
            regions::wifi_mac::REGION,
            dma.clone(),
            busy,
            NOTHING_ELSE,
            FromFacts,
        ));
        for region in [
            regions::bt_bb::REGION,
            regions::bus_monitor::REGION,
            regions::cache::REGION,
            regions::clic::REGION,
            regions::cnnt_sys::REGION,
            regions::coex::REGION,
            regions::ecc::REGION,
            regions::efuse::REGION,
            regions::fe::REGION,
            regions::hp_alive_sys::REGION,
            regions::hp_apm::REGION,
            regions::hp_mem_apm::REGION,
            regions::hp_sys::REGION,
            regions::hp_sys_clkrst::REGION,
            regions::i2c_ana_mst::REGION,
            regions::i2c_ana_mst_mem::REGION,
            regions::interrupt_core0::REGION,
            regions::iomux_mspi_pin::REGION,
            regions::lp_ana_peri::REGION,
            regions::lp_aon_clkrst::REGION,
            regions::lp_apm::REGION,
            regions::lp_periclkrst::REGION,
            regions::lp_sys::REGION,
            regions::lp_tsens::REGION,
            regions::lp_wdt::REGION,
            regions::memspi2::REGION,
            regions::memspi3::REGION,
            regions::modem_datadump::REGION,
            regions::modem_lpcon::REGION,
            regions::modem_pwr::REGION,
            regions::modem_syscon::REGION,
            regions::pmu::REGION,
            regions::pvt::REGION,
            regions::spi0::REGION,
            regions::spi1::REGION,
            regions::systimer::REGION,
            regions::timg0::REGION,
            regions::timg1::REGION,
            regions::trng::REGION,
            regions::usb_device::REGION,
            regions::wifi_bb::REGION,
            regions::wifi_mac::REGION,
        ] {
            let _block = log.block(region, 0);
        }
        Self {
            log,
            dma,
            accesses: [Cell::new(0), Cell::new(0)],
            seen,
            mark: image.mark,
            chosen,
            aired,
            pauses: image.pauses(),
            told: image.enters.and_then(|enters| enters.told),
            fact: image.enters.and_then(|enters| enters.fact),
            played: play.map(Played::new),
            cycles: 0,
        }
    }
}

impl Chip<'_> {
    /// Whether the MAC's line is up: a cause stands that its handler is to see.
    pub(crate) fn interrupts(&self) -> bool {
        self.log.answers().interrupts().is_up()
    }

    /// `frame` comes to the MAC, which writes it behind its header in the ring and raises what it raises of a
    /// PPDU's end.
    pub(crate) fn lands(&self, frame: &[u8]) -> Result<(), String> {
        let mac = self.log.answers();
        let length = |more: usize| {
            u16::try_from(frame.len().saturating_add(more))
                .map(u16::to_le_bytes)
                .map_err(|error| error.to_string())
        };
        let mut unit = vec![0; FRAME_AT];
        // Its FCS, and that with the descriptor's own four octets; no error behind them.
        if let Some(tail) = unit.last_chunk_mut::<8>() {
            let ([a, b], [c, d]) = (length(4)?, length(8)?);
            *tail = [a, b, c, d, 0, 0, 0, 0];
        }
        unit.extend_from_slice(frame);
        unit.resize(unit.len().next_multiple_of(4), 0);
        let fate = mac.receiver().air(&unit, Air::Addressed);
        if fate != Fate::Stored {
            return Err(format!("a frame was not stored: {fate:?}"));
        }
        if let [refused, ..] = mac.receiver().refused().as_slice() {
            return Err(format!("the ring lends what it links: {refused:?}"));
        }
        let bank = mac.interrupts();
        for causes in bank.begins().lands_last() {
            bank.raise(causes);
        }
        Ok(())
    }

    /// What the image has no room for of the scenario that is played.
    pub(crate) fn left_out(&self) -> Option<&str> {
        self.played.as_ref()?.left_out.as_deref()
    }

    /// Why the scenario that is played does not hold.
    pub(crate) fn failure(&self) -> Option<&str> {
        self.played.as_ref()?.failure.as_deref()
    }

    /// The air takes every chain that is published, and each is acknowledged whole: how many they were, and the frames, each
    /// as its buffer has it, for a scenario that is played.
    fn airs(&self) -> (usize, Vec<Vec<u8>>) {
        let mac = self.log.answers();
        let started = mac.started();
        let mut frames = Vec::new();
        for chain in &started {
            if self.played.is_some() {
                frames.extend(self.dma.sent(chain.head));
            }
            if let Some(start) = self.first_number(chain.head) {
                // The numbers that went, and no other: an acknowledgement of one that never went has the engine
                // send what follows alone.
                let bitmap = u64::MAX
                    .checked_shr(u64::BITS.saturating_sub(self.dma.frames(chain.head)))
                    .unwrap_or(0);
                mac.capture(chain.queue, Captured { start, bitmap });
            }
            mac.take_on_air(chain.queue);
            mac.end(chain.queue);
        }
        if !started.is_empty() {
            mac.interrupts().raise(status::TX_COMPLETE_MASK);
        }
        (started.len(), frames)
    }

    /// The sequence number of the frame whose descriptor's address has the low bits `head`; none where it is no data
    /// with a number of its TID.
    fn first_number(&self, head: u32) -> Option<u16> {
        let buffer = self
            .dma
            .load(self.dma.descriptor_at(head).checked_add(4)?, 4)?;
        // QoS Data.
        let first = self.dma.load(buffer.checked_add(MPDU_AT)?, 1)?;
        if first != 0x88 {
            return None;
        }
        let control = self.dma.load(
            buffer.checked_add(MPDU_AT)?.checked_add(SEQUENCE_CONTROL)?,
            2,
        )?;
        u16::try_from(control >> 4).ok()
    }
}

const fn octets(width: Width) -> usize {
    match width {
        Width::Byte => 1,
        Width::Half => 2,
        Width::Word => 4,
    }
}

const fn journal(width: Width) -> Option<Journal> {
    match width {
        Width::Byte => Some(Journal::Byte),
        Width::Half => None,
        Width::Word => Some(Journal::Word),
    }
}

fn one(count: &Cell<u64>) {
    count.set(count.get().saturating_add(1));
}

impl Bus for Chip<'_> {
    fn load(&mut self, at: At, width: Width, _: At, _: Repeat) -> Loaded {
        if let Some(value) = self.dma.load(at.get(), octets(width)) {
            return Loaded::Value(value);
        }
        let Some((memory, offset)) = self.log.block_at(at) else {
            return Loaded::NotMine;
        };
        let Some(width) = journal(width) else {
            return Loaded::Refused;
        };
        one(&self.accesses[0]);
        Loaded::Value(self.log.read_at(memory, offset, width))
    }

    fn store(&mut self, at: At, width: Width, value: u32, _: At) -> Stored {
        let bytes = value.to_le_bytes();
        if let Some(bytes) = bytes.get(..octets(width))
            && self.dma.store(at.get(), bytes).is_some()
        {
            return Stored::Done;
        }
        let Some((memory, offset)) = self.log.block_at(at) else {
            return Stored::NotMine;
        };
        let Some(width) = journal(width) else {
            return Stored::Refused;
        };
        one(&self.accesses[1]);
        self.log.write_at(memory, offset, width, value);
        Stored::Done
    }

    fn is_memory(&self, at: At) -> bool {
        self.dma.inside(at.get(), 1).is_some()
    }

    fn call(&mut self, target: At, registers: &mut Registers) -> Called {
        self.seen.calls(target, registers, self.mark);
        let (asks, case) = self.chosen;
        if Some(target.get()) == asks {
            registers.set(Reg::A0, case);
            return Called::Taken;
        }
        if Some(target.get()) == self.aired {
            let (chains, frames) = self.airs();
            if let Some(played) = &mut self.played {
                for frame in &frames {
                    played.aired(frame);
                }
            }
            let ended = u32::try_from(chains).unwrap_or(u32::MAX);
            registers.set(Reg::A0, ended);
            return Called::Taken;
        }
        let argument = |register| registers.get(register).unwrap_or(0);
        let (first, second) = (argument(Reg::A0), argument(Reg::A1));
        if Some(target.get()) == self.told {
            // It lands frames meanwhile, which is the chip's to do.
            let mut played = self.played.take();
            let answer = played.as_mut().map_or(told::OVER, |played| {
                played.told(first, |frame| self.lands(frame))
            });
            self.played = played;
            registers.set(Reg::A0, answer);
            return Called::Taken;
        }
        if Some(target.get()) == self.fact {
            if let Some(played) = &mut self.played {
                played.says(first, second);
            }
            return Called::Taken;
        }
        if self.pauses.contains(&target.get()) {
            return Called::Paused;
        }
        Called::NotTaken
    }

    fn read_csr(&mut self, csr: u16, _: At) -> Option<u32> {
        // SOURCE: RISC-V Privileged Architecture, "CSR Listing": `mcycle`, `minstret`.
        match csr {
            0xb00 | 0xb02 => {
                self.cycles = self.cycles.wrapping_add(320);
                Some(self.cycles)
            }
            _ => Some(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chain has the frames up to the descriptor that names no next, whatever lies behind it.
    #[test]
    fn a_chain_ends_at_the_descriptor_that_names_no_next() {
        const BASE: u32 = 0x2f00_1000;
        let dma = Dma::new(BASE, vec![0; 5 * DESCRIPTOR]);
        let at = |descriptor: u32| BASE + descriptor * 12;
        for (descriptor, next) in [(0, at(1)), (1, at(2)), (2, 0), (3, at(4)), (4, 0)] {
            dma.store(at(descriptor) + 8, &next.to_le_bytes())
                .expect("the descriptor lies there");
        }
        for (head, frames) in [(0, 3), (2, 1), (3, 2)] {
            assert_eq!(dma.frames(at(head) & 0xf_ffff), frames, "from {head}");
        }
    }

    /// Each frame of a chain is read where its own descriptor names it, and one that lies nowhere has nothing in it.
    #[test]
    fn the_frames_of_a_chain_are_read_where_they_lie() {
        const BASE: u32 = 0x2f00_1000;
        let dma = Dma::new(BASE, vec![0; 100]);
        for (descriptor, buffer, next) in [(0, BASE + 40, BASE + 12), (1, BASE + 200, 0)] {
            let at = BASE + descriptor * 12;
            dma.store(at + 4, &u32::to_le_bytes(buffer)).unwrap();
            dma.store(at + 8, &u32::to_le_bytes(next)).unwrap();
        }
        dma.store(BASE + 40 + MPDU_AT, &[1, 2, 3]).unwrap();
        let sent = dma.sent(BASE & 0xf_ffff);
        assert_eq!((sent.len(), &sent[0][..3]), (2, &[1, 2, 3][..]));
        assert_eq!(sent[0].len(), 100 - 48);
        assert!(sent[1].is_empty());
    }
}
