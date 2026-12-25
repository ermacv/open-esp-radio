//! The words our registration writes over the models, for a run on a board: each with the bits
//! that our writes decide and their end. Nothing of the vendor is run or read here.
//!
//! The registration runs twice, over memories filled with zeros and with ones. A bit of a written
//! word that ends the same in both is decided by our writes, whatever the word held before.

use oer_analysis_journal_run::planes::Mark;
use oer_portable_machine_model::{Direction, Entry, JournalLog};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{PhyConfig, PhyState};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    RadioMemories, SensorPower, with_powered_sensed_hardware,
};

use crate::{ours::Counting, registration};

struct Word {
    block: &'static str,
    address: u32,
    offset: u32,
    end: u32,
    writes: usize,
}

type Ended = (Vec<Word>, Vec<(String, u8)>);

/// The registration's models, the analog registers holding `fill` before their first write.
fn devices(analog: u8, detector: registration::Detector) -> registration::Devices {
    let mut devices = registration::devices(detector);
    if analog != 0 {
        devices.analog = oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster::new(
            oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript::Idle(
                oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle::AtFirstRead,
            ),
            registration::Settled(
                oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten::new(0xff),
            ),
        );
    }
    devices
}

fn run(fill: u32, analog: u8, detector: registration::Detector) -> Result<Ended, String> {
    let mut log: JournalLog<registration::Devices, Mark> =
        JournalLog::marked(devices(analog, detector));
    let memories = RadioMemories::new(&mut log, fill);
    let counter = Counting::new(&log);
    let mut state = PhyState::new(PhyConfig::production());
    let mut words = Vec::new();
    let mut bytes = Vec::new();
    with_powered_sensed_hardware(&log, memories, SensorPower::ForRegistration, |hardware| {
        let begins = log.entries().len();
        crate::ours::to_end(
            registration::ours(&counter, hardware, &mut state),
            registration::POLLS,
        )
        .ok_or("the registration did not end")?
        .map_err(|failed| format!("the registration failed: {failed:?}"))?;
        let mut writes = std::collections::BTreeMap::new();
        for entry in log.entries().get(begins..).unwrap_or_default() {
            if let Entry::Access(access) = entry
                && access.direction == Direction::Write
            {
                let bytes =
                    usize::try_from(access.offset.get()).map_err(|error| error.to_string())?;
                if std::env::var("OER_DUMP").is_ok_and(|places| {
                    places.contains(&format!("{}+0x{:03x}", access.region.name(), bytes & !3))
                }) {
                    println!("{}+0x{bytes:03x} {:#010x}", access.region.name(), access.value);
                }
                *writes
                    .entry((access.region.name(), bytes & !3))
                    .or_insert(0_usize) += 1;
            }
        }
        for (region, values) in log.memories() {
            for (index, value) in values.iter().enumerate() {
                let offset = index * 4;
                if let Some(count) = writes.get(&(region.name(), offset)) {
                    let offset = u32::try_from(offset).map_err(|error| error.to_string())?;
                    words.push(Word {
                        block: region.name(),
                        address: u32::try_from(region.base().get())
                            .map_err(|error| error.to_string())?
                            .wrapping_add(offset),
                        offset,
                        end: *value,
                        writes: *count,
                    });
                }
            }
        }
        bytes = registration::state(&log)
            .analog
            .into_iter()
            .map(|(address, byte)| {
                let digits = format!("{address:?}")
                    .split(|c: char| !c.is_ascii_digit())
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                (digits, byte)
            })
            .collect();
        Ok::<(), String>(())
    })
    .map_err(|error| format!("{error:?}"))??;
    Ok((words, bytes))
}

/// The file: a line a word, `word BLOCK+OFFSET ADDRESS DECIDED END WRITES`.
pub fn file() -> Result<String, String> {
    use registration::Detector::{Far, Near};
    let (zeros, analog) = run(0, 0, Near)?;
    let (ones, _) = run(u32::MAX, 0, Near)?;
    let (behind, analog_ones) = run(0, 0xff, Near)?;
    let (far, _) = run(0, 0, Far)?;
    let follows = |words: &[Word], word: &Word| {
        words
            .iter()
            .find(|other| other.address == word.address)
            .map_or(u32::MAX, |other| other.end ^ word.end)
    };
    let mut out = String::from(
        "# our registration over the models: place, address, bits decided, end, writes\n",
    );
    let mut parted = Vec::new();
    for word in &zeros {
        let Some(other) = ones.iter().find(|other| other.address == word.address) else {
            parted.push(word.address);
            continue;
        };
        let decided = !(word.end ^ other.end);
        out.push_str(&format!(
            "word {}+0x{:03x} {:#010x} {decided:#010x} {:#010x} {} {:#x} {:#x}\n",
            word.block,
            word.offset,
            word.address,
            word.end & decided,
            word.writes,
            follows(&behind, word) & decided,
            follows(&far, word) & decided
        ));
    }
    for (address, byte) in &analog {
        let other = analog_ones
            .iter()
            .find(|(other, _)| other == address)
            .map_or(!*byte, |(_, other)| *other);
        let decided = !(byte ^ other);
        out.push_str(&format!(
            "analog {address} {:#04x} {decided:#04x}\n",
            byte & decided
        ));
    }
    if !parted.is_empty() || zeros.len() != ones.len() {
        return Err(format!(
            "the two runs write other words: {} and {}, {parted:x?}",
            zeros.len(),
            ones.len()
        ));
    }
    Ok(out)
}
