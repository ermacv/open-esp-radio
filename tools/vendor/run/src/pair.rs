//! A trial of the comparison by pairs of short procedures (oer-notes
//! `tasks/683`): the ROM's `phy_tsens_temp_read`, run alone on the ROM,
//! against our temperature read (`observe_temperature_with_hal`), from the
//! same scripted models: the DAC the sensor's field holds and the code the
//! sensor reads. Each side is read at the bus's level (`bus_view`): its
//! commands of the analog bus and every other access, in order.
//!
//! The pair's statement of how ours differs ([`expected_ours`]) is code in
//! this module and nowhere else: the product carries no mark for it.

use oer_chips_esp32s31_hal::{
    peripherals::analog_bus::model::{
        AnalogAsWritten, AnalogMaster, Command, HostScript, OnTheBus, ReadWrite, bus_view,
    },
    radio::phy::{
        devices::{PbusScript, PhyDevices, SensorOutput, TemperatureSensor, WifiBaseband},
        i2c::analog_i2c,
        registers::journal::{HostIdle, RadioMemories, with_hardware},
    },
};
use oer_chips_esp32s31_radio_phy::{
    PhyConfig, PhyState, TemperatureRange, observe_temperature_with_hal, selected_from,
};
use oer_tools_analysis_journal_run::{image::Image, planes::Mark, run};
use oer_tools_analysis_riscv_execute::{Contents, Memory, Segment};
use oer_tools_test_journal::{Access, AsWritten, Entry, JournalLog};

use crate::ours::Counting;

/// The vendor's function.
pub const FUNCTION: &str = "phy_tsens_temp_read";

/// The ROM's pointer to its PHY state (`phy_param_rom`, `.bss`): zero until
/// the library's init points it at `phy_param`.
pub const STATE_POINTER: &str = "phy_param_rom";

/// Where the pair puts the block the pointer names, outside every segment
/// of the ROM, and its length.
const STATE_BLOCK: u32 = 0xfffd_0000;
const STATE_BYTES: usize = 64;

/// The ROM's image as the pair starts the vendor's read: `phy_param_rom`
/// pointing at a zeroed block. The read and its callees touch two fields
/// through it, both written before they are read: the temperature at +0
/// (`phy_tsens_temp_read`, `sh a0, 0(s1)` then `lh a0, 0(a5)`) and the
/// range's index at +22 (`phy_tsens_temp_read_local` `sb a0, 22(s1)`, then
/// `phy_set_tsens_range_` `lbu a1, 22(a5)`). SOURCE: Blobray
/// `function-records` of the five functions on `pin:esp32s31/rom`.
///
/// # Errors
///
/// The ROM names no `phy_param_rom`, or the block cannot be placed.
pub fn started(mut rom: Image) -> Result<Image, String> {
    let pointer = rom
        .object(STATE_POINTER)
        .ok_or_else(|| format!("the ROM has no `{STATE_POINTER}`"))?;
    let segments: Vec<Segment> = rom
        .memory
        .segments()
        .iter()
        .map(|segment| {
            let at = pointer
                .checked_sub(segment.base())
                .and_then(|offset| usize::try_from(offset).ok());
            match (segment.contents(), at) {
                (Contents::Data(bytes), Some(offset))
                    if offset.saturating_add(4) <= bytes.len() =>
                {
                    let mut bytes = bytes.clone();
                    if let Some(word) = bytes.get_mut(offset..offset.saturating_add(4)) {
                        word.copy_from_slice(&STATE_BLOCK.to_le_bytes());
                    }
                    Segment::new(segment.base(), Contents::Data(bytes))
                }
                _ => segment.clone(),
            }
        })
        .collect();
    rom.memory = Memory::new(segments).map_err(|error| format!("{error:?}"))?;
    rom.give(Segment::new(
        STATE_BLOCK,
        Contents::Data(vec![0; STATE_BYTES]),
    ))
    .map_err(|error| format!("{error:?}"))?;
    Ok(rom)
}

/// The sensor's DAC field.
const DAC: analog_i2c::Field = analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;

/// One case: the DAC the field holds when the read begins, and the code
/// the sensor reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    pub dac: u8,
    pub code: u8,
}

/// Every DAC of the table and the reset's, each with a code that keeps
/// most ranges and one that leaves them.
pub const CASES: [Case; 12] = {
    const fn case(dac: u8, code: u8) -> Case {
        Case { dac, code }
    }
    [
        case(5, 0),
        case(5, 200),
        case(7, 0),
        case(7, 200),
        case(15, 0),
        case(15, 50),
        case(11, 0),
        case(11, 50),
        case(10, 0),
        case(10, 50),
        case(0, 0),
        case(0, 200),
    ]
};

type Devices = PhyDevices<AsWritten>;

/// The models of `case`: every analog register reads `case.dac` until
/// written (the DAC field is the register's low bits), the sensor reads
/// `case.code`.
fn devices(case: Case) -> Devices {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(case.dac),
        ),
        AsWritten,
    );
    devices.temperature = TemperatureSensor::new(SensorOutput::Code(case.code));
    devices
}

/// One step of a side at the bus's level: a command of the analog bus, or
/// another access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Command(Command),
    Access(Access),
}

/// `entries` at the bus's level, marks left out.
fn steps(entries: &[Entry<Mark>]) -> Vec<Step> {
    bus_view(entries)
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Access(access) => Some(Step::Access(access)),
            Entry::Mark(OnTheBus::Command(command)) => Some(Step::Command(command)),
            Entry::Mark(OnTheBus::Mark(_)) => None,
        })
        .collect()
}

/// What one case's two runs left.
pub struct Ran {
    pub ours: Vec<Step>,
    pub vendor: Vec<Step>,
    pub vendor_end: run::Ended,
}

/// The library's installer of its leaves into the ROM's function table
/// (`rom_phyFuns`): the ROM's bus leaves read the analog master's host map
/// through that table, and the library replaces them
/// (`phy_get_i2c_hostid_new`, `phy_get_i2c_read_mask_new`). SOURCE: Blobray
/// `callers` of `phy_get_i2c_hostid_new` on `pin:esp32s31/libphy`; the ROM
/// alone programs the host map `0x1a00`/`0xfffffdff` where the library's
/// leaves and ours program `0x3fa00`/`0xfffff7ff` (this trial's first run).
pub const INSTALLER: &str = "phy_get_romfunc_addr";

/// Run `case` on both sides: ours, then the vendor's: `installer`, then
/// `entry` of `image`, each call to `hold` taken as a hold. The vendor's
/// steps are those of `entry` alone.
pub fn run(image: &Image, (installer, entry): (u32, u32), hold: Option<u32>, case: Case) -> Ran {
    let mut ours_log = JournalLog::marked(devices(case));
    let memories = RadioMemories::new(&mut ours_log, 0);
    {
        let log = &ours_log;
        let counter = Counting::new(log);
        let mut state = PhyState::new(PhyConfig::production());
        // A failure of ours is its record's: the steps show it.
        let _ = with_hardware(log, memories, |hardware| {
            observe_temperature_with_hal(&counter, hardware, &mut state)
        });
    }
    let mut vendor_log = JournalLog::marked(devices(case));
    let _placed: RadioMemories = RadioMemories::new(&mut vendor_log, 0);
    let (installed, read) = run::run_after(
        image,
        (installer, &[]),
        &[],
        (entry, |_: &Memory| Vec::new()),
        run::Calls {
            hold,
            answered: &[],
            marked: &[],
            span: None,
            overridden: &[],
        },
        &vendor_log,
        &mut |_, _| {},
    );
    let (vendor_end, begins) = match read {
        Some(read) => (read.run.ended, read.begins),
        None => (installed.ended, 0),
    };
    Ran {
        ours: steps(&ours_log.entries()),
        vendor: steps(vendor_log.entries().get(begins..).unwrap_or_default()),
        vendor_end,
    }
}

/// A step as a report prints it.
pub fn text(step: &Step) -> String {
    match step {
        Step::Command(command) => format!(
            "{:?} {:?} {:#04x}/{} = {:#04x} (DAC {})",
            command.host,
            command.direction,
            command.address.block(),
            command.address.index(),
            command.byte,
            DAC.extract(command.byte)
        ),
        Step::Access(access) => format!(
            "{:?} {}+{:#05x} = {:#010x}",
            access.direction,
            access.region.name(),
            access.offset,
            access.value
        ),
    }
}

/// Whether `step` is a command of the DAC's register.
fn of_dac(step: &Step) -> Option<Command> {
    match step {
        Step::Command(command) if command.address == DAC.address() => Some(*command),
        _ => None,
    }
}

/// The field write of `template` (the vendor's own: its read of the DAC's
/// register and its write, with the master's words between) as it reads
/// `found` and writes `written` in the DAC's field.
fn field_write(template: &[Step], found: u8, written: u8) -> Vec<Step> {
    template
        .iter()
        .map(|step| match of_dac(step) {
            Some(command) => Step::Command(Command {
                byte: DAC.insert_truncated(
                    command.byte,
                    match command.direction {
                        ReadWrite::Read => found,
                        ReadWrite::Write => written,
                    },
                ),
                ..command
            }),
            None => *step,
        })
        .collect()
}

/// How ours differs from the vendor's `phy_tsens_temp_read`, stated over
/// the vendor's steps: what ours is expected to do where the vendor did
/// `vendor`, from `case`. The vendor's steps are three parts: the DAC's
/// read (to its command), the sensor's code (`lp_tsens`'s control word),
/// and the range's field write (a read of the DAC's register, then its
/// write), present where the vendor writes.
///
/// 1. **The DAC at reset is primed.** Where the read finds DAC 0 (a cold
///    start's), the vendor's `phy_tsens_dac_to_index(0)` gives index 5 of
///    its five-entry table and reads past its end; ours writes the first
///    range's DAC, 5, by a field write right after the read, and takes
///    that range. SOURCE: HIL_OPEN_PHY_COLD_2026_07_28 (a cold start
///    reaches the first pass with DAC 0), ROM_REV0_PHY_TSENS (the index
///    past the table), VENDOR_ORACLE_OPEN_TEMPERATURE_POWER (the vendor's
///    handoff writes DAC 5 first); the owner's word, 2026-12-13 (oer-notes
///    `tasks/671`, block 5).
/// 2. **Each side selects from the range it entered with.** After the
///    prime ours selects from DAC 5's range and the code
///    (`selected_from(Dac5, code)`); the vendor from the entry it read past
///    its table. Ours writes its selection by the same field write, reading
///    DAC 5, where DAC 5's range does not hold the code's temperature, and
///    writes nothing where it does. SOURCE: as 1.
///
/// Every other step is the vendor's, exactly; at any DAC of the table the
/// two are the same.
pub fn expected_ours(case: Case, vendor: &[Step]) -> Vec<Step> {
    if case.dac != 0 {
        return vendor.to_vec();
    }
    // The DAC's read: to its command, the first of the DAC's register.
    let Some(read_end) = vendor.iter().position(|step| of_dac(step).is_some()) else {
        return Vec::new();
    };
    // The sensor's code: the next access that is no command.
    let Some(code_at) = vendor
        .iter()
        .enumerate()
        .skip(read_end.saturating_add(1))
        .find_map(|(at, step)| matches!(step, Step::Access(_)).then_some(at))
    else {
        return Vec::new();
    };
    let (head, rest) = vendor.split_at(read_end.saturating_add(1));
    let (between, rest) = rest.split_at(code_at.saturating_sub(read_end.saturating_add(1)));
    let (code, template) = rest.split_at(1);
    let prime = TemperatureRange::Dac5;
    let next = selected_from(prime, case.code);
    let mut out: Vec<Step> = head.to_vec();
    out.extend(field_write(template, case.dac, prime.dac()));
    out.extend_from_slice(between);
    out.extend_from_slice(code);
    if next != prime {
        out.extend(field_write(template, prime.dac(), next.dac()));
    }
    out
}
