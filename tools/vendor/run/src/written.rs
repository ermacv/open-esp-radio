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

fn run(fill: u32) -> Result<Ended, String> {
    let mut log: JournalLog<registration::Devices, Mark> =
        JournalLog::marked(registration::devices(registration::Detector::Near));
    let memories = RadioMemories::new(&mut log, fill);
    let counter = Counting::new(&log);
    let mut state = PhyState::new(PhyConfig::production());
    let mut words = Vec::new();
    let mut analog = Vec::new();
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
        analog = registration::state(&log)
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
    Ok((words, analog))
}

/// The file: a line a word, `word BLOCK+OFFSET ADDRESS DECIDED END WRITES`.
pub fn file() -> Result<String, String> {
    let (zeros, analog) = run(0)?;
    let (ones, _) = run(u32::MAX)?;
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
            "word {}+0x{:03x} {:#010x} {decided:#010x} {:#010x} {}\n",
            word.block,
            word.offset,
            word.address,
            word.end & decided,
            word.writes
        ));
    }
    for (address, byte) in &analog {
        out.push_str(&format!("analog {address} {byte:#04x}\n"));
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
