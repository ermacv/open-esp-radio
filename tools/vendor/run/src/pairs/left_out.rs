//! The steps of the vendor's that ours does not make, named whole.
//!
//! A pair whose expectation is the vendor's steps without some of them says which they are: the place, whether it is
//! read or written, which bits the write clears and which it sets, in the vendor's order, each as often as it comes.
//! [`left_out`] takes out these and no other. A step that the vendor makes no more stays in the expectation, and so does
//! one that is another than its name; ours has neither, so the pair parts on it.

use oer_analysis_journal_run::planes::Time;
use oer_portable_machine_model::{Direction, Region};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_hal::analog_i2c::Address;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::ReadWrite;

use super::Step;

/// A word of a block.
pub type Place = (Region, Offset);

/// What of the vendor's ours does not make.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gone {
    /// A read that no write of the same word follows at once: its value is the hardware's.
    Read(Place),
    /// A read as [`Self::Read`] that ours makes too, and which stays: what is named next lies behind it.
    Stays(Place),
    /// The read right before a write of the same word, which stays.
    ReadOfAWrite(Place),
    /// A read and the write of the same word behind it, which holds what was read without the bits `clears` and with
    /// the bits `sets`.
    Change {
        place: Place,
        clears: u32,
        sets: u32,
    },
    /// The write of a [`Self::Change`] whose read stands right ahead of it and stays: what is left out begins
    /// with the write.
    WriteOfAChange {
        place: Place,
        clears: u32,
        sets: u32,
    },
    /// A write of `value`, whatever the word held.
    Store { place: Place, value: u32 },
    /// The command that reads an analog register, and the wait for its host where it was busy: the byte
    /// is the hardware's.
    Analog(Address),
}

impl Gone {
    /// How many steps of `steps` it is, which begin with it behind `ahead`; none where they do not.
    fn begins(self, ahead: Option<&Step>, steps: &[Step]) -> Option<usize> {
        let access = |at: usize, place: Place, direction| match steps.get(at) {
            Some(Step::Access(access))
                if (access.region, access.offset) == place && access.direction == direction =>
            {
                Some(access.value)
            }
            _ => None,
        };
        match self {
            Self::Read(place) | Self::Stays(place) => {
                access(0, place, Direction::Read)?;
                access(1, place, Direction::Write).is_none().then_some(1)
            }
            Self::ReadOfAWrite(place) => {
                access(0, place, Direction::Read)?;
                access(1, place, Direction::Write).map(|_| 1)
            }
            Self::Change {
                place,
                clears,
                sets,
            } => {
                let held = access(0, place, Direction::Read)?;
                let written = access(1, place, Direction::Write)?;
                (written == held & !clears | sets).then_some(2)
            }
            Self::WriteOfAChange {
                place,
                clears,
                sets,
            } => {
                let held = super::found_at(ahead?, place.0, place.1)?;
                (access(0, place, Direction::Write)? == held & !clears | sets).then_some(1)
            }
            Self::Store { place, value } => {
                (access(0, place, Direction::Write)? == value).then_some(1)
            }
            Self::Analog(address) => matches!(steps.first(), Some(Step::Command(command))
                if command.direction == ReadWrite::Read && command.address == address)
            .then(|| match steps.get(1) {
                Some(Step::Time(Time::Wait { .. })) => 2,
                _ => 1,
            }),
        }
    }

    /// As a report prints it.
    pub(super) fn text(self) -> String {
        let place = |(region, offset): Place| format!("{}+{offset:#05x}", region.name());
        match self {
            Self::Read(at) | Self::Stays(at) => format!("Read {}", place(at)),
            Self::ReadOfAWrite(at) => format!("Read {} before its write", place(at)),
            Self::Change {
                place: at,
                clears,
                sets,
            } => format!(
                "Read and Write {}, clearing {clears:#010x} and setting {sets:#010x}",
                place(at)
            ),
            Self::WriteOfAChange {
                place: at,
                clears,
                sets,
            } => format!(
                "Write {}, clearing {clears:#010x} and setting {sets:#010x}",
                place(at)
            ),
            Self::Store { place: at, value } => format!("Write {} = {value:#010x}", place(at)),
            Self::Analog(address) => {
                format!("Read {:#04x}/{}", address.block(), address.index())
            }
        }
    }
}

/// A read of the analog register at `address`, whose block is `slave`, as the ROM makes it: the hosts are selected, a slave
/// is let answer, the command, and the read of the selection with which the next transaction begins. What stands ahead,
/// this one's own read of the selection, is the next one's.
///
/// SOURCE: ROM_REV0_PHY_I2C.
pub(super) const fn read_of(address: Address, slave: u32) -> [Gone; 4] {
    use oer_soc_espressif_esp32s31_testing_models::words::{ANALOG_SELECTION, ANALOG_SLAVES, Word};
    const fn place(word: Word) -> Place {
        (word.region, word.offset)
    }
    /// The hosts that serve each block, as the ROM writes them, and the bits that it writes them into.
    const HOSTS: u32 = 0x0003_fa00;
    const SELECTIONS: u32 = 0x0003_fff0;
    let selection = place(ANALOG_SELECTION);
    [
        Gone::WriteOfAChange {
            place: selection,
            clears: SELECTIONS,
            sets: HOSTS,
        },
        Gone::Store {
            place: place(ANALOG_SLAVES),
            value: !slave,
        },
        Gone::Analog(address),
        Gone::ReadOfAWrite(selection),
    ]
}

/// `vendor` without the steps `gone`, which come in this order.
pub(super) fn left_out(vendor: &[Step], gone: &[Gone]) -> Vec<Step> {
    let mut kept = Vec::with_capacity(vendor.len());
    let mut rest = vendor;
    for gone in gone {
        let found = (0..rest.len()).find_map(|at| {
            let from = rest.get(at..)?;
            let ahead = vendor
                .len()
                .checked_sub(from.len())
                .and_then(|at| vendor.get(at.checked_sub(1)?));
            let steps = gone.begins(ahead, from)?;
            // What stays goes with what lies ahead of it.
            let kept = if matches!(gone, Gone::Stays(_)) {
                steps
            } else {
                0
            };
            Some((rest.get(..at.checked_add(kept)?)?, from.get(steps..)?))
        });
        match found {
            Some((before, behind)) => {
                kept.extend_from_slice(before);
                rest = behind;
            }
            None => kept.push(Step::Lacks(*gone)),
        }
    }
    kept.extend_from_slice(rest);
    kept
}

#[cfg(test)]
pub(super) mod tests;
