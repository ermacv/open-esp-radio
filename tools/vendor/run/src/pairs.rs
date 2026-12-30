//! Pairs: one function of the vendor's against one of ours, for a
//! procedure in which ours departs from the vendor by decision, and for no
//! other. A pair runs both from a stated start on the same models, reads
//! each side at the bus's level with what it asks of time, and holds where
//! both sides ended well and ours is what the pair's expectation computes
//! from the vendor's steps.
//!
//! The expectation ([`Pair::expected`]) is a function of the vendor's
//! steps: each stated difference with its reason and its `SOURCE:` in the
//! pair's module, every other step the vendor's exactly. It is never a
//! list written out by hand, and nothing of it lies in the product.
//!
//! In a whole run the pair's expectation stands over the vendor's steps of
//! each call of its function, and ours is compared with it there
//! ([`crate::standing`]).

use core::ops::Range;
use oer_analysis_journal_run::{
    image::Image,
    planes::{self, Mark, Planed, Time, Viewed},
    run,
};
use oer_analysis_riscv_execute::{Contents, Memory, Reg, Segment};
use oer_ip_espressif_wifi_mac_model::{activity::MacActivityModel, interrupts::MacInterruptBank};
use oer_portable_machine_model::{
    Answers as DeviceAnswers, BlockWords, Direction, Entry, EntryIndex, JournalLog, RawAccess,
    Read, Region, RunDuration, Write,
};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_soc_espressif_esp32s31_hal::analog_i2c::Address as Analog;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::Command;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::OnTheBus;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::ReadWrite;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::bus_view;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::radio::stand;

use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::{phy::devices::PhyDevices, regions};

use crate::ours::Counting;
use crate::within::Within;

pub mod ampdu_delimiters;
pub mod bssid_set;
pub mod bt_tx_pwctrl;
pub mod chain_started;
pub mod chain_taken_back;
pub mod coexistence;
pub mod crystal_duty;
pub mod dco_control;
pub mod dis_hw_set_freq;
pub mod foreign_words;
pub mod frequency_table;
pub mod he_ampdu_length;
pub mod he_co_hosted;
pub mod he_leave;
pub mod he_packet_padding;
pub mod he_rts_threshold;
pub mod interface_edca;
pub mod interface_end;
pub mod iq_est_enable;
pub mod key_end;
mod key_installed;
mod left_out;
pub mod mac_address;
pub mod mac_interrupt;
pub mod mac_quiet;
pub mod mac_start;
pub mod mac_stop;
pub mod mac_tx_program;
pub mod move_powers;
pub mod open_i2c;
pub mod pbus_memory;
pub mod rate_evaluated;
pub mod rate_good;
pub mod rate_highest;
mod rates;
pub mod ring_published;
mod rx_agreement_added;
mod rx_agreement_ended;
mod rx_agreement_moved;
pub mod rx_gain_heard;
pub mod scan_rule;
pub mod second_bank;
pub mod sounding_report;
pub mod station_rule_end;
pub mod synthesizer_ready;
pub mod systimer_target;
pub mod tone_sar;
pub mod trigger_answers;
pub mod trigger_queue;
pub mod tsens;
pub mod tsens_init;
pub mod tx_ended;
pub mod tx_errors;
pub mod tx_iq;
pub mod txdc_pwdet;
pub mod txdc_search;
pub mod xpd_rf;

/// The models a pair's sides run over.
pub type Devices = PhyDevices<MacInterruptBank<Activity>>;

/// How the MAC's activity answers a pair.
pub enum Activity {
    /// No device: the word reads as written.
    AsWritten,
    /// Busy for a time after each request to stop.
    Busy(MacActivityModel<FromFacts>),
}

impl DeviceAnswers for Activity {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        match self {
            Self::AsWritten => {}
            Self::Busy(mac) => mac.read(block, read),
        }
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        match self {
            Self::AsWritten => {}
            Self::Busy(mac) => mac.written(block, write),
        }
    }
}

/// The words of a pair's models that no device of theirs owns, the MAC's interrupt bank among them: as
/// they were written.
pub const fn written() -> MacInterruptBank<Activity> {
    MacInterruptBank::as_written(regions::wifi_mac::REGION, Activity::AsWritten)
}

/// The models of a pair that asks nothing of a device: PBUS idle, every word as written.
pub fn as_written<C>(_case: C) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        written(),
    )
}

/// One step of a side: a command of the analog bus, another access, what
/// the code asks of time there, or, after them, an octet it left in a
/// structure of memory the hardware reads or what it answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Command(Command),
    Access(RawAccess),
    Time(Time),
    /// The octet left in the field `of` a structure.
    Left {
        of: &'static str,
        octet: u8,
    },
    /// What the function answered: the vendor's `a0` at its return.
    Answer(u32),
    /// In an expectation alone: steps of ours's own, as many as it makes, in
    /// the place of a procedure that departs from the vendor's order and not
    /// from its result. The [`Self::Ends`] behind it say all that they leave
    /// ([`left`]).
    Own,
    /// What the steps of [`Self::Own`] leave a word or an analog register at.
    Ends(End),
    /// In an expectation alone: a step that ours leaves out and the vendor makes no more, so that the pair
    /// parts on it ([`left_out::left_out`]).
    Lacks(left_out::Gone),
}

/// What a stretch of steps leaves a place that it writes: its last value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Word {
        region: Region,
        offset: Offset,
        value: u32,
    },
    /// An analog register behind the bus.
    Byte { address: Analog, byte: u8 },
    /// In an expectation alone: a word that the hardware writes and no side does, as the last read of the stretch
    /// found it. Its bits of `lanes` hold a value from `least` to `greatest`, the others are `rest`.
    Found {
        region: Region,
        offset: Offset,
        lanes: u32,
        least: u32,
        greatest: u32,
        rest: u32,
    },
}

/// `vendor` with `pace` held between the samples of each wait of the word at `offset` in `region`: for a pair
/// that says why ours does so.
fn with_pace(vendor: &[Step], region: Region, offset: Offset, pace: RunDuration) -> Vec<Step> {
    vendor
        .iter()
        .map(|step| match *step {
            Step::Time(Time::Wait {
                word,
                bound,
                pace: _,
                ended,
            }) if word == (planes::Word { region, offset }) => Step::Time(Time::Wait {
                word,
                bound,
                pace: Some(pace),
                ended,
            }),
            other => other,
        })
        .collect()
}

/// The word that `step`, a read of `offset` in `region`, found.
pub fn found_at(step: &Step, region: Region, offset: Offset) -> Option<u32> {
    match step {
        Step::Access(access)
            if access.direction == Direction::Read
                && (access.region, access.offset) == (region, offset) =>
        {
            Some(access.value)
        }
        _ => None,
    }
}

/// The last read of `offset` in `region` among `steps`.
fn last_read(steps: &[Step], region: Region, offset: Offset) -> Option<Step> {
    steps
        .iter()
        .rev()
        .find(|step| found_at(step, region, offset).is_some())
        .copied()
}

impl End {
    /// What `step` leaves the place it writes; none for a step that writes none.
    fn of(step: &Step) -> Option<Self> {
        match step {
            Step::Access(access) if access.direction == Direction::Write => Some(Self::Word {
                region: access.region,
                offset: access.offset,
                value: access.value,
            }),
            Step::Command(command) if command.direction == ReadWrite::Write => Some(Self::Byte {
                address: command.address,
                byte: command.byte,
            }),
            _ => None,
        }
    }

    /// Whether `self` and `other` are of one place.
    fn of_one_place(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Word { region, offset, .. },
                Self::Word {
                    region: other,
                    offset: at,
                    ..
                },
            ) => region == other && offset == at,
            (Self::Byte { address, .. }, Self::Byte { address: other, .. }) => address == other,
            _ => false,
        }
    }

    /// Whether the last read of `steps` found the word as a [`Self::Found`] says; what a stretch writes is no matter
    /// of this.
    fn is_found_by(&self, steps: &[Step]) -> bool {
        let Self::Found {
            region,
            offset,
            lanes,
            least,
            greatest,
            rest,
        } = *self
        else {
            return true;
        };
        last_read(steps, region, offset)
            .and_then(|step| found_at(&step, region, offset))
            .is_some_and(|word| {
                (least..=greatest).contains(&(word & lanes)) && word & !lanes == rest
            })
    }

    fn text(&self) -> String {
        match self {
            Self::Found {
                region,
                offset,
                least,
                greatest,
                ..
            } => format!(
                "the last read of {}+{offset:#05x} finds {least:#x} to {greatest:#x}",
                region.name()
            ),
            Self::Word {
                region,
                offset,
                value,
            } => format!("{}+{offset:#05x} left at {value:#010x}", region.name()),
            Self::Byte { address, byte } => format!(
                "{:#04x}/{} left at {byte:#04x}",
                address.block(),
                address.index()
            ),
        }
    }
}

/// What `steps` leave: each place they write once, by its last value, in the
/// order of the first writes.
pub fn ends(steps: &[Step]) -> Vec<End> {
    let mut ends: Vec<End> = Vec::new();
    for end in steps.iter().filter_map(End::of) {
        match ends.iter_mut().find(|one| one.of_one_place(&end)) {
            Some(one) => *one = end,
            None => ends.push(end),
        }
    }
    ends
}

impl Step {
    /// Whether ours's `self` is the vendor's `other`: a command or an
    /// access exactly; time by what it asks ([`planes::same_ask`]: a hold
    /// and a timer's wait by their length, a wait by its word, its end and
    /// its bound where both state one).
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Time(one), Self::Time(two)) => {
                planes::same_ask(&Planed::Time(*one), &Planed::Time(*two))
            }
            _ => self == other,
        }
    }

    /// The step as a report prints it.
    pub fn text(&self) -> String {
        match self {
            Self::Command(command) => format!(
                "{:?} {:?} {:#04x}/{} = {:#04x}",
                command.host,
                command.direction,
                command.address.block(),
                command.address.index(),
                command.byte,
            ),
            Self::Access(access) => format!(
                "{:?} {}+{:#05x} = {:#010x}",
                access.direction,
                access.region.name(),
                access.offset,
                access.value
            ),
            Self::Time(time) => match time {
                Time::Hold(asked) => format!("hold {} µs", asked.as_micros()),
                Time::Spun(length) => format!("clock read for {} µs", length.as_micros()),
                Time::Timer(asked) => format!("timer {} µs", asked.as_micros()),
                Time::Wait {
                    word,
                    bound,
                    pace,
                    ended,
                } => format!(
                    "wait {}+{:#05x}, bound {:?}, pace {:?}, {ended:?}",
                    word.region.name(),
                    word.offset,
                    bound.map(RunDuration::as_micros),
                    pace.map(RunDuration::as_micros)
                ),
                Time::Unended(bound) => format!("poll within {} µs", bound.as_micros()),
                Time::Unplaced(mark) => format!("mark {mark:?}"),
            },
            Self::Left { of, octet } => format!("left {of} = {octet}"),
            Self::Answer(value) => format!("answer {value}"),
            Self::Own => "steps of ours's own".to_owned(),
            Self::Ends(end) => end.text(),
            Self::Lacks(gone) => format!("the vendor's {}, which it does not make", gone.text()),
        }
    }
}

/// A record at the bus's level ([`bus_view`]): which of its entries is a
/// command of a host, and which a busy poll of one.
#[derive(Clone, Debug, Default)]
pub struct Bus {
    commands: std::collections::BTreeMap<EntryIndex, Command>,
    /// The accesses that are none of a host's control word's.
    others: std::collections::BTreeSet<EntryIndex>,
}

impl Bus {
    /// The bus's level of `entries`.
    pub fn of(entries: &[Entry<Mark>]) -> Self {
        let mut bus = Self::default();
        for (at, entry) in bus_view(entries) {
            match entry {
                Entry::Mark(OnTheBus::Command(command)) => {
                    bus.commands.insert(at, command);
                }
                Entry::Access(_) => {
                    bus.others.insert(at);
                }
                Entry::Mark(OnTheBus::Mark(_))
                | Entry::Fence(_)
                | Entry::Asked(_)
                | Entry::Spun(_) => {}
            }
        }
        bus
    }

    /// The step `viewed`, an entry of the record's view, is: a write of a
    /// host's control word its command, another access and time themselves;
    /// none for a busy poll of a host.
    pub fn step(&self, viewed: &Viewed) -> Option<Step> {
        match viewed.entry {
            Planed::Access(access) => match self.commands.get(&viewed.at) {
                Some(command) => Some(Step::Command(*command)),
                None => self
                    .others
                    .contains(&viewed.at)
                    .then_some(Step::Access(access)),
            },
            Planed::Time(time) => Some(Step::Time(time)),
        }
    }
}

/// `entries` as steps: the journal's view (its accesses, its time) with
/// each write of a host's control word read as its command, and the reads of
/// those words (the busy polls) left out.
pub fn steps(entries: &[Entry<Mark>]) -> Vec<Step> {
    let bus = Bus::of(entries);
    planes::view(entries)
        .iter()
        .filter_map(|viewed| bus.step(viewed))
        .collect()
}

/// [`steps`], each with the entry of the record it is.
pub fn numbered_steps(entries: &[Entry<Mark>]) -> Vec<(EntryIndex, Step)> {
    let bus = Bus::of(entries);
    planes::view(entries)
        .iter()
        .filter_map(|viewed| bus.step(viewed).map(|step| (viewed.at, step)))
        .collect()
}

/// What `steps` leave ([`ends`]) but in the places that `behind`, the steps after
/// them, write again: those hold what they hold there.
pub fn left(steps: &[Step], behind: &[Step]) -> Vec<End> {
    let again = ends(behind);
    let mut left = ends(steps);
    left.retain(|end| !again.iter().any(|one| one.of_one_place(end)));
    left
}

/// The first step where ours is not the expectation, by its index, and each
/// side's step there (none where that side has ended).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Departure {
    pub at: usize,
    pub ours: Option<Step>,
    pub expected: Option<Step>,
}

/// `ours` held against `expected`, step by step ([`Step::same`]): where each
/// [`Step::Own`] stands for steps of ours, by their indices. Such a stretch ends
/// where the expectation's steps behind it follow, up to the next stretch, and it
/// left what the expectation says and no other place, but for those that the steps
/// behind it write again ([`left`]).
///
/// # Errors
///
/// The first step that differs; where a stretch's end is sought, of the ends tried the
/// one that ours follows furthest.
pub fn matched(ours: &[Step], expected: &[Step]) -> Result<Vec<Range<usize>>, Box<Departure>> {
    matched_from(ours, 0, expected)
}

/// [`matched`] of ours's steps from `at` on.
fn matched_from(
    ours: &[Step],
    mut at: usize,
    mut expected: &[Step],
) -> Result<Vec<Range<usize>>, Box<Departure>> {
    while let Some((step, rest)) = expected.split_first() {
        if *step == Step::Own {
            return own_matched(ours, at, rest);
        }
        match ours.get(at) {
            Some(one) if one.same(step) => at = at.saturating_add(1),
            other => {
                return Err(Box::new(Departure {
                    at,
                    ours: other.copied(),
                    expected: Some(*step),
                }));
            }
        }
        expected = rest;
    }
    match ours.get(at) {
        None => Ok(Vec::new()),
        Some(more) => Err(Box::new(Departure {
            at,
            ours: Some(*more),
            expected: None,
        })),
    }
}

/// A stretch of ours's own from `at` on, `expected` what follows its
/// [`Step::Own`].
fn own_matched(
    ours: &[Step],
    at: usize,
    expected: &[Step],
) -> Result<Vec<Range<usize>>, Box<Departure>> {
    let left = expected
        .iter()
        .take_while(|step| matches!(step, Step::Ends(_)))
        .count();
    let (left, behind) = expected.split_at_checked(left).unwrap_or((expected, &[]));
    let next = behind
        .split(|step| *step == Step::Own)
        .next()
        .unwrap_or_default();
    let again = ends(next);
    let mut furthest = Departure {
        at,
        ours: ours.get(at).copied(),
        expected: next.first().copied(),
    };
    // With nothing behind it the stretch runs to the end.
    let first = if behind.is_empty() { ours.len() } else { at };
    for end in first..=ours.len() {
        let follows = ours
            .get(end..)
            .and_then(|rest| rest.get(..next.len()))
            .is_some_and(|rest| rest.iter().zip(next).all(|(one, two)| one.same(two)));
        if !follows {
            continue;
        }
        let made = ours.get(at..end).unwrap_or_default();
        let misfound = left.iter().find_map(|step| match step {
            Step::Ends(end @ End::Found { region, offset, .. }) if !end.is_found_by(made) => {
                Some((last_read(made, *region, *offset), Some(*step)))
            }
            _ => None,
        });
        let parted = misfound.or_else(|| parted_end(&self::left(made, next), left, &again));
        let tried = match parted {
            Some((ours, expected)) => Err(Box::new(Departure {
                at: end,
                ours,
                expected,
            })),
            None => matched_from(ours, end, behind),
        };
        match tried {
            Ok(mut own) => {
                own.insert(0, at..end);
                return Ok(own);
            }
            Err(departure) if departure.at >= furthest.at => furthest = *departure,
            Err(_) => {}
        }
    }
    Err(Box::new(furthest))
}

/// Where what a stretch `made` is not what it is expected to leave, but for the places that the
/// steps behind it write `again`: each side's, none where that side does not write the place.
fn parted_end(
    made: &[End],
    expected: &[Step],
    again: &[End],
) -> Option<(Option<Step>, Option<Step>)> {
    let expected: Vec<End> = expected
        .iter()
        .filter_map(|step| match step {
            Step::Ends(End::Found { .. }) => None,
            Step::Ends(end) if !again.iter().any(|one| one.of_one_place(end)) => Some(*end),
            _ => None,
        })
        .collect();
    let other = |ends: &[End], of: &End| ends.iter().find(|one| one.of_one_place(of)).copied();
    expected
        .iter()
        .map(|end| (other(made, end), Some(*end)))
        .chain(made.iter().map(|end| (Some(*end), other(&expected, end))))
        .find(|(ours, expected)| ours != expected)
        .map(|(ours, expected)| (ours.map(Step::Ends), expected.map(Step::Ends)))
}

/// Whether ours's `steps` are `expected` ([`matched`]).
pub fn holds(ours: &[Step], expected: &[Step]) -> bool {
    matched(ours, expected).is_ok()
}

/// How the vendor's side starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    /// A function of the ROM's, in the library-linked image: the library's
    /// installer of its leaves into the ROM's function table
    /// ([`INSTALLER`]) run first, and the ROM's PHY state pointer
    /// ([`STATE_POINTER`]) on a block of the pair's that holds nothing yet
    /// ([`with_state_block`]).
    RomInLibrary,
    /// A function of the library, in the same image, started the same way.
    InLibrary,
    /// A function of the MAC library, in an image of its own: the pinned
    /// `libpp.a` over the ROM. Nothing runs before it.
    Mac,
    /// A function of the ROM, in that image. Nothing runs before it.
    Rom,
    /// As [`Self::Mac`], the library's installer of its leaves into the ROM's table of
    /// the MAC's functions ([`MAC_INSTALLER`]) run first.
    MacInstalled,
}

impl Start {
    /// The installer's arguments: the MAC's takes the features the image was
    /// built with, none here, so the entries of a feature stay empty.
    const fn installing(self) -> &'static [(Reg, u32)] {
        match self {
            Self::MacInstalled => &[(Reg::A0, 0)],
            Self::RomInLibrary | Self::InLibrary | Self::Mac | Self::Rom => &[],
        }
    }
}

/// The library's installer of its leaves into the ROM's function table
/// (`rom_phyFuns`): the ROM's bus leaves read the analog master's host map
/// through that table, and the library replaces them
/// (`phy_get_i2c_hostid_new`, `phy_get_i2c_read_mask_new`). The
/// registration runs it second. SOURCE: Blobray `callers` of
/// `phy_get_i2c_hostid_new` on `pin:esp32s31/libphy`; run on the ROM alone
/// the ROM's own leaves program the host map `0x1a00`/`0xfffffdff` where
/// the library's and ours program `0x3fa00`/`0xfffff7ff`.
pub const INSTALLER: &str = "phy_get_romfunc_addr";

/// The MAC library's installer: it asks the operating system's interface for
/// the ROM's table (`pp_wdev_funcs`) and fills it, the library's leaves where
/// they replace the ROM's. The firmware's start runs it before the MAC's.
/// SOURCE: the pinned `libpp.a`, `wdev_funcs_init`.
pub const MAC_INSTALLER: &str = "wdev_funcs_init";

/// The ROM's pointer to its PHY state (`phy_param_rom`, `.bss`): zero until
/// the library's init points it at `phy_param`.
pub const STATE_POINTER: &str = "phy_param_rom";

/// Where a pair puts the block the pointer names, outside every segment of
/// the image, and its length.
const STATE_BLOCK: Address<Space> = Address::new(0xfffd_0000);
const STATE_BYTES: usize = 64;

/// `image` with `value` in the word of its data at `offset` of the object
/// `name`.
///
/// # Errors
///
/// The image names no such object in its data, or its memory cannot be
/// placed again.
fn stored(mut image: Image, name: &str, offset: Within, value: u32) -> Result<Image, String> {
    let word = image
        .object(name)
        .and_then(|object| offset.at(object))
        .ok_or_else(|| format!("the image has no `{name}`"))?;
    let mut written = false;
    let segments: Vec<Segment> = image
        .memory
        .segments()
        .iter()
        .map(|segment| {
            let at = word
                .checked_sub(segment.base())
                .and_then(|offset| usize::try_from(offset.get()).ok());
            match (segment.contents(), at) {
                (Contents::Data(bytes), Some(offset)) => {
                    let mut bytes = bytes.clone();
                    if let Some(held) = bytes.get_mut(offset..offset.saturating_add(4)) {
                        held.copy_from_slice(&value.to_le_bytes());
                        written = true;
                    }
                    Segment::new(segment.base(), Contents::Data(bytes))
                }
                _ => segment.clone(),
            }
        })
        .collect();
    if !written {
        return Err(format!("`{name}` is no word of the image's data"));
    }
    image.memory = Memory::new(segments).map_err(|error| format!("{error:?}"))?;
    Ok(image)
}

/// `image` with `octet` at `at` of its data's object `name`, the other octets of that word as they are.
///
/// # Errors
///
/// As [`stored`].
pub fn with_octet(image: Image, name: &str, at: Within, octet: u8) -> Result<Image, String> {
    let (lane, word) = (at.get() % 4, Within::octets(at.get() & !3));
    let held = image
        .object(name)
        .and_then(|object| crate::within::read(&image.memory, word.at(object)?, 4))
        .and_then(|octets| <[u8; 4]>::try_from(octets).ok())
        .ok_or_else(|| format!("the image has no `{name}`"))?;
    let mut octets = held;
    for (place, to) in (0_u32..).zip(&mut octets) {
        if place == lane {
            *to = octet;
        }
    }
    stored(image, name, word, u32::from_le_bytes(octets))
}

/// `image` with `phy_param_rom` pointing at a block of the pair's that holds nothing yet:
/// what the ROM's procedure reads through it, it has written first, or it stops there (each
/// pair says which fields, with its `SOURCE:`).
///
/// # Errors
///
/// The image names no `phy_param_rom`, or the block cannot be placed.
pub fn with_state_block(image: Image) -> Result<Image, String> {
    let mut image = stored(image, STATE_POINTER, Within::START, STATE_BLOCK.get())?;
    image
        .give(Segment::new(
            STATE_BLOCK,
            Contents::Stack(vec![None; STATE_BYTES]),
        ))
        .map_err(|error| format!("{error:?}"))?;
    Ok(image)
}

/// Our side of a pair: our procedure for a case over the journal's
/// memories, and what it made ([`Made`]) or its failure, in words.
pub type RunOurs<C> =
    for<'c> fn(C, &Counting<'c, Devices>, &'c JournalLog<Devices, Mark>) -> Result<Made, String>;

/// What our side made of a case.
pub struct Made {
    /// The count of the journal's entries when it began: what our side did before it is no part
    /// of the comparison.
    pub begins: usize,
    /// The count of the journal's entries when the procedure returned.
    pub entries: usize,
    /// What it left in the memory the pair compares, as steps; none for a
    /// pair of accesses alone.
    pub left: Vec<Step>,
}

impl Made {
    /// The entries of `log` and nothing left in memory.
    pub fn accesses(log: &JournalLog<Devices, Mark>) -> Self {
        Self::accesses_from(log, 0)
    }

    /// The entries of `log` from its `begins`th on and nothing left in memory.
    pub fn accesses_from(log: &JournalLog<Devices, Mark>, begins: usize) -> Self {
        Self {
            begins,
            entries: log.entries().len(),
            left: Vec::new(),
        }
    }
}

/// What the vendor's side of a pair is given of memory and what is read of
/// it after the function returned: its structures, at the pair's addresses.
pub struct Structures<C> {
    /// The segments a case adds to the image.
    pub given: fn(C) -> Vec<Segment>,
    /// The octets the function left in them, as steps.
    pub left: fn(&Memory) -> Vec<Step>,
}

/// The length of a structure a pair lays.
const STRUCTURE_BYTES: usize = 256;

/// `segment`, a [`structure`], with `written` in it too.
fn restated(segment: &Segment, written: &[(usize, &[u8])]) -> Segment {
    let mut octets = match segment.contents() {
        Contents::Stack(octets) => octets.clone(),
        _ => Vec::new(),
    };
    state(&mut octets, written);
    Segment::new(segment.base(), Contents::Stack(octets))
}

/// `written` into `octets`, each an offset and its octets.
fn state(octets: &mut [Option<u8>], written: &[(usize, &[u8])]) {
    for &(offset, stated) in written {
        for (to, from) in octets.iter_mut().skip(offset).zip(stated) {
            *to = Some(*from);
        }
    }
}

/// What every word that no model answers holds as a run of a pair begins; the pair is run from each.
#[derive(Clone, Copy, Debug)]
pub enum Starts {
    /// Zeros and ones: a bit that one side clears and the other keeps shows from ones alone, and one that it sets
    /// from zeros alone.
    ZerosAndOnes,
    /// The pair's own, and why the two would not do; the table says it.
    Its {
        fills: &'static [u32],
        why: &'static str,
    },
}

impl Starts {
    /// The words.
    pub const fn fills(self) -> &'static [u32] {
        match self {
            Self::ZerosAndOnes => &[0, u32::MAX],
            Self::Its { fills, .. } => fills,
        }
    }

    /// Why the pair has its own; none where it has not.
    pub const fn why(self) -> Option<&'static str> {
        match self {
            Self::ZerosAndOnes => None,
            Self::Its { why, .. } => Some(why),
        }
    }
}

/// What a pair states of octets that the vendor's function reads and whose value changes nothing that is compared:
/// neither zero nor a value that anybody would write. An octet that decides something is stated as what it is.
const READ_AND_UNUSED: [u8; 4] = [0xa5; 4];

/// `octets` of [`READ_AND_UNUSED`], four at most.
fn unused(octets: usize) -> &'static [u8] {
    READ_AND_UNUSED.get(..octets).unwrap_or(&READ_AND_UNUSED)
}

/// A structure at `base` that holds `written`, each an offset and its octets. Nobody has said what the rest
/// holds: a function that reads it stops there, and its pair with it.
fn structure(base: Address<Space>, written: &[(usize, &[u8])]) -> Segment {
    let mut bytes = vec![None; STRUCTURE_BYTES];
    state(&mut bytes, written);
    Segment::new(base, Contents::Stack(bytes))
}

/// What a pointer of the vendor's data points to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pointee {
    /// An object of the image, by its symbol.
    Object(&'static str),
    /// A structure the pair gives ([`Pair::structures`]), by its address:
    /// what a part of the firmware outside the image provides.
    Given(Address<Space>),
}

/// A word of an object of the vendor's data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Datum {
    /// The object, by its symbol.
    pub object: &'static str,
    /// The word's place in it.
    pub offset: Within,
    pub value: u32,
}

/// What an octet of the vendor's stack holds that nothing wrote.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unwritten {
    /// The run stops where the code reads one.
    Refused,
    /// This. A pair whose function reads such an octet and uses none of it runs
    /// the case twice, with two octets: the same steps show it.
    Holds(u8),
}

/// What of a function's answer a pair compares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answers {
    /// Nothing: its steps are what it does.
    Left,
    /// Its `a0`, as [`Step::Answer`]: a function of its arguments and of
    /// memory. Ours gives its own among [`Made::left`].
    Compared,
}

/// What a pair expects of ours, computed from the vendor's steps.
#[derive(Clone, Copy)]
pub enum Expected<C> {
    /// From one call's steps alone: the expectation stands in a whole run
    /// too, wherever the vendor's run calls the function.
    Call(fn(&[Step]) -> Vec<Step>),
    /// From the pair's case as well, which a whole run does not name: there
    /// a call of the function is compared as any other.
    Case(fn(C, &[Step]) -> Vec<Step>),
    /// As [`Self::Case`], from what every word held as the run began as well.
    CaseFrom(fn(C, u32, &[Step]) -> Vec<Step>),
    /// From what the words held as well, which the start says: the pair's, and that of one call in a whole
    /// run. Each is given what every word held as its run began.
    Start {
        pair: fn(u32, &[Step]) -> Vec<Step>,
        in_run: fn(u32, &[Step]) -> Vec<Step>,
    },
}

impl<C> Expected<C> {
    /// From what every word held as the run began, alike in the pair and in a whole run.
    const fn from_the_start(expected: fn(u32, &[Step]) -> Vec<Step>) -> Self {
        Self::Start {
            pair: expected,
            in_run: expected,
        }
    }
}

/// Whether the steps of a [`First`] are among those that a pair compares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstSteps {
    /// They are not: it only leaves the pair's own function what that one reads.
    LeftOut,
    /// They are, before the pair's own function's: the pair is of the two calls in their order.
    Compared,
}

/// A function of the vendor's that runs before a pair's own.
pub struct First<C> {
    /// Its symbol.
    pub vendor: &'static str,
    pub steps: FirstSteps,
    /// Its arguments for a case, in its registers.
    pub arguments: fn(C) -> Vec<(Reg, u32)>,
}

/// A pair: the vendor's symbol, our procedure, the start, the cases, the
/// models of a case, our side's run, the stated differences and the
/// expectation computed from the vendor's steps.
pub struct Pair<C: Copy + 'static> {
    /// The pair's name on the command line.
    pub name: &'static str,
    /// The vendor's function, by its symbol.
    pub vendor: &'static str,
    /// Ours, by its path.
    pub ours: &'static str,
    pub start: Start,
    /// The vendor's function that fills what this one reads, run before it, in place of an
    /// installer.
    pub first: Option<First<C>>,
    /// The vendor's function's arguments for a case, in its registers.
    pub arguments: fn(C) -> Vec<(Reg, u32)>,
    /// The structures of memory the vendor's function works over; `None`
    /// for a pair of accesses alone.
    pub structures: Option<Structures<C>>,
    /// Each pointer of the vendor's data the function reads through, by its
    /// symbol, with what the vendor's own start leaves it at; the `SOURCE:` is
    /// the pair's module's.
    pub pointers: &'static [(&'static str, Pointee)],
    /// Each word of the vendor's data the function reads that is no pointer, and
    /// what it holds: as another part of the firmware leaves it, or as the pair's
    /// module says.
    pub data: &'static [Datum],
    /// What the vendor's stack holds where nothing wrote it, for a case.
    pub stack: fn(C) -> Unwritten,
    /// Whether what the function answers is compared, after its other steps.
    pub answers: Answers,
    pub cases: &'static [C],
    /// What its runs begin from.
    pub starts: Starts,
    /// The models a case runs over, made fresh for each side.
    pub models: fn(C) -> Devices,
    /// Our side: our procedure for a case called over the blocks of the
    /// journal's memories (lent as the procedure needs them), and how it
    /// ended: the count of the journal's entries when the procedure
    /// returned (what follows, such as a guard's take-down at the end of
    /// its scope, is not compared) with what it left in memory, or its
    /// failure, in words.
    pub run_ours: RunOurs<C>,
    /// The vendor's calls the run answers instead of running them, by
    /// symbol, each with how: a procedure between a
    /// pair's edges that is not the pair's subject, by the value it gives in `a0`, or a function
    /// of its arguments alone, computed. Ours leaves the same
    /// out: its side is the edges alone.
    pub answered: &'static [(&'static str, run::Answered)],
    /// Each stated difference's name; its reason and `SOURCE:` are the
    /// expectation's, in the pair's module.
    pub differences: &'static [&'static str],
    /// What ours is expected to do where the vendor did `vendor`.
    pub expected: Expected<C>,
}

/// One case's two runs.
pub struct Ran {
    /// How our procedure ended.
    pub ours_end: Result<(), String>,
    pub ours: Vec<Step>,
    pub vendor: Vec<Step>,
    pub expected: Vec<Step>,
    pub vendor_end: run::Ended,
    /// The weak functions of the library the vendor's side called.
    pub weak: std::collections::BTreeSet<Address<Space>>,
}

/// What a case came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Both sides ended well, and ours is what the pair expects.
    Holds,
    /// Both ended well, and ours is something else.
    Parts,
    /// Ours failed, or the vendor's did not return as its ABI asks: their
    /// steps are not the whole of either, and are not judged.
    Stopped,
}

impl Ran {
    /// What the case came to.
    pub fn outcome(&self) -> Outcome {
        if self.ours_end.is_err() || !matches!(self.vendor_end, run::Ended::Returned { .. }) {
            Outcome::Stopped
        } else if holds(&self.ours, &self.expected) {
            Outcome::Holds
        } else {
            Outcome::Parts
        }
    }
}

/// The calls a pair answers, `names` with their values, each at its address
/// by `function`.
///
/// # Errors
///
/// A name the image does not have: the vendor's code no longer calls what
/// the pair says it does.
fn answers(
    names: &[(&str, run::Answered)],
    function: impl Fn(&str) -> Option<Address<Space>>,
) -> Result<Vec<(Address<Space>, run::Answered)>, String> {
    names
        .iter()
        .map(|(name, value)| {
            function(name)
                .map(|at| (at, *value))
                .ok_or_else(|| format!("the image has no `{name}`, which the pair answers"))
        })
        .collect()
}

impl<C: Copy> Pair<C> {
    /// The pair as it stands in a whole run, where its expectation does.
    const fn standing(&self) -> Option<Standing> {
        let expected = match self.expected {
            Expected::Call(expected) => InRun::Call(expected),
            Expected::Start { in_run, .. } => InRun::Start(in_run, 0),
            Expected::Case(_) | Expected::CaseFrom(_) => return None,
        };
        Some(Standing {
            name: self.name,
            expected,
            before: None,
        })
    }

    /// The pair as it stands in a whole run, where one of its calls has its counterpart of ours
    /// before the run's compared part.
    const fn standing_before(&self, before: &'static Before) -> Option<Standing> {
        match self.standing() {
            Some(standing) => Some(Standing {
                before: Some(before),
                ..standing
            }),
            None => None,
        }
    }

    /// Run `case` over words that hold `fill`: ours, then the vendor's from `image` (already started as
    /// [`Self::start`] says, its installer, where the start has one, at
    /// `installer`), each call to
    /// `hold` taken as a hold. The vendor's steps are its function's alone.
    ///
    /// # Errors
    ///
    /// The image does not hold what the pair names: a call it answers, a
    /// pointer, the object it points to, or a place for its structures. The
    /// pair is then no comparison of that image.
    pub fn run(
        &self,
        image: &Image,
        (installer, entry): (Option<Address<Space>>, Address<Space>),
        hold: Option<Address<Space>>,
        (case, fill): (C, u32),
    ) -> Result<Ran, String> {
        let ours_log = JournalLog::marked((self.models)(case));
        stand(&ours_log, fill);
        ours_log.block(regions::systimer::REGION, fill);
        ours_log.block(regions::efuse::REGION, fill);
        let ended = {
            let log = &ours_log;
            let counter = Counting::new(log);
            (self.run_ours)(case, &counter, log)
        };
        let entries = ours_log.entries();
        let ours = match &ended {
            Ok(Made {
                begins,
                entries: made,
                left,
            }) => {
                let mut ours = steps(entries.get(*begins..*made).unwrap_or(&entries));
                ours.extend_from_slice(left);
                ours
            }
            Err(_) => steps(&entries),
        };
        let ours_end = ended.map(|_| ());
        let vendor_log = JournalLog::marked((self.models)(case));
        stand(&vendor_log, fill);
        vendor_log.block(regions::systimer::REGION, fill);
        vendor_log.block(regions::efuse::REGION, fill);
        // A name of another library is at the address that the link gave it.
        let outside = |name: &str| {
            let mut names = mac_start::OUTSIDE.iter();
            names.find(|(given, _)| *given == name).map(|&(_, at)| at)
        };
        let answered = answers(self.answered, |name| {
            image.function(name).or_else(|| outside(name))
        })?;
        let mut image = image.clone();
        for (pointer, pointee) in self.pointers {
            let to = match pointee {
                Pointee::Object(object) => image
                    .object(object)
                    .ok_or_else(|| format!("the image has no `{object}`"))?,
                Pointee::Given(address) => *address,
            };
            image = stored(image, pointer, Within::START, to.get())?;
        }
        for datum in self.data {
            image = stored(image, datum.object, datum.offset, datum.value)?;
        }
        if let Unwritten::Holds(octet) = (self.stack)(case) {
            image = image.with_unwritten_stack(octet);
        }
        if let Some(structures) = &self.structures {
            for segment in (structures.given)(case) {
                image
                    .give(segment)
                    .map_err(|error| format!("the vendor's structures: {error:?}"))?;
            }
        }
        let calls = run::Calls {
            hold,
            answered: &answered,
            marked: &[],
            paired: &[],
            weak: image.weak(),
        };
        let before = match &self.first {
            Some(first) => {
                let entry = image
                    .function(first.vendor)
                    .ok_or_else(|| format!("the image has no `{}`", first.vendor))?;
                Some((entry, (first.arguments)(case)))
            }
            None => installer.map(|installer| (installer, self.start.installing().to_vec())),
        };
        let (ran, begins, left) = match before {
            Some((installer, given)) => {
                let (installed, read) = run::run_after(
                    &image,
                    (installer, &given),
                    &[],
                    (entry, |_: &Memory| (self.arguments)(case)),
                    calls,
                    &vendor_log,
                );
                match read {
                    Some(read) => (read.run, read.begins, Some(read.left)),
                    None => (installed, 0, None),
                }
            }
            None => (
                run::run(&image, entry, &(self.arguments)(case), calls, &vendor_log),
                0,
                None,
            ),
        };
        let begins = match &self.first {
            Some(first) if first.steps == FirstSteps::Compared => 0,
            Some(_) | None => begins,
        };
        let mut vendor = steps(vendor_log.entries().get(begins..).unwrap_or_default());
        if let (Some(structures), Some(left)) = (&self.structures, &left) {
            vendor.extend((structures.left)(left));
        }
        if self.answers == Answers::Compared {
            vendor.extend(ran.answer.map(Step::Answer));
        }
        let expected = match self.expected {
            Expected::Call(expected) => expected(&vendor),
            Expected::Start { pair, .. } => pair(fill, &vendor),
            Expected::Case(expected) => expected(case, &vendor),
            Expected::CaseFrom(expected) => expected(case, fill, &vendor),
        };
        Ok(Ran {
            ours_end,
            ours,
            vendor,
            expected,
            vendor_end: ran.ended,
            weak: ran.weak,
        })
    }
}

/// The pairs, by name: each pair's runner, so that the tool runs one or
/// every one.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub enum Paired {
    /// `phy_tsens_temp_read` against our temperature read.
    TsensTempRead,
    /// `phy_open_i2c_xpd_new` against our opening of the bus's power.
    OpenI2cXpd,
    /// The same, from a SAR whose reset is released.
    OpenI2cXpdResetReleased,
    /// `phy_dis_hw_set_freq_new` against our switch of the hardware frequency
    /// control off.
    DisHwSetFreq,
    /// `phy_xpd_rf_new` against our power-off of the RF circuits.
    XpdRf,
    /// `phy_set_chan_freq_hw_init`, the frequency's registers, its table and its commands, against ours.
    SynthesizerReady,
    SynthesizerSwitch,
    ToneSar,
    PwdetCodeCal,
    IqEstEnable,
    FrequencyTable,
    /// `phy_pbus_rx_dco_cal`, the RX DC offset's calibration, against the hold of its control field.
    DcoWhole,
    /// `phy_set_pbus_mem`, the PBUS memory's entries and bounds, against ours.
    PbusMemory,
    /// `phy_rfcal_txiq`, the TX IQ's calibration in its two forms, against ours.
    TxIq,
    /// `phy_get_mac_addr`, which ours has no counterpart of.
    MacAddress,
    /// `phy_tsens_read_init` against the sensor's power-on for a
    /// registration.
    TsensReadInit,
    /// `phy_set_tsens_power(1)` against the sensor's power-on behind a switch-off.
    TsensPower,
    /// `phy_txdc_cal_pwdet_init` against our TX DC through the power
    /// detector inside its fields' level.
    TxdcPwdet,
    /// `phy_bt_tx_pwctrl_init` against our Bluetooth TX power's level.
    BtTxPwctrl,
    /// `phy_txdc_cal_pwdet_new`, the TX DC's search through the power detector, against ours.
    TxdcSearch,
    /// `phy_xtal_duty_cal_init` against our calibration of the crystal's duty.
    CrystalDuty,
    /// `phy_xtal_duty_cal`'s hold of the RX DCO's control, against our level of it.
    DcoXtalDuty,
    /// `phy_set_rx_gain_table`'s hold of it.
    DcoRxGainTable,
    /// `phy_set_rx_gain_table` whole, against ours that listens before it.
    RxGainHeard,
    /// `phy_pbus_rx_dco_cal_1step_new`'s hold of it.
    DcoOneStep,
    /// `ppProcTxSecFrame`'s count of an HT subframe's empty delimiters
    /// against our device's.
    AmpduDelimiters,
    /// `rx11AXRate2AMPDULimit`'s longest HE aggregate of a rate against the
    /// longest ours makes.
    HeAmpduLength,
    /// `hal_he_set_bss_color`, the last call of the vendor's leave of an HE network, against our leave.
    HeLeave,
    /// `hal_he_set_packet_padding_us`, the packet padding of the five constellations, against ours.
    HePacketPadding,
    /// `trc_set_bf_report_rate`, the rate of a sounding's report by the link's metric, against ours.
    SoundingReport,
    /// `ic_get_he_rts_threshold_bytes`, the longest PSDU without an RTS by a network's threshold
    /// of time, against ours.
    HeRtsThreshold,
    /// `lmacTxFrame`, the start of a queue's chain, against ours.
    ChainStarted,
    /// `hal_mac_deinit`, the MAC asked to stop around a move of the channel,
    /// against our quiet.
    MacQuiet,
    ChainTakenBack,
    ChainOnAir,
    /// `lmacProcessTxComplete`, the completion of a frame alone, against ours.
    SingleEnded,
    /// The same of an aggregate.
    AggregateEnded,
    /// `lmacProcessTxError`, what each detail of a transmission's error is, against ours.
    TxError,
    /// `lmacProcessTxRtsError`, the same of an RTS's error.
    RtsError,
    /// `hal_init`, the MAC's cold start in one call, against our preparation.
    MacStart,
    /// `hal_init_tx_pwr`, the powers of the channel the MAC was moved to, against ours, which its
    /// release follows.
    MovePowers,
    /// `hal_deinit`, the words the vendor's stop takes back in the MAC's
    /// block, against what our stop writes of them.
    MacStop,
    /// `hal_mac_tx_set_ppdu`, a queue's words of one PPDU, against the unit's
    /// program in each format.
    MacTxProgram,
    /// The same of the PPDU that the vendor arms for a Trigger, from words where the arming shows.
    MacTxProgramTrigger,
    /// The same of a beacon, whose queue is another with us.
    BeaconQueue,
    /// `hal_agreement_add_rx_ba`, a station's receive agreement in each entry of the bank.
    RxAgreementAdded,
    /// `hal_agreement_del_rx_ba`, the end of a station's receive agreement, against ours.
    RxAgreementEnded,
    /// `hal_agreement_clr_rx_ba`, a running receive agreement moved to another window, against our
    /// end and addition.
    RxAgreementMoved,
    /// `wDev_Insert_KeyEntry`, a key written into its entry, against ours.
    KeyInstalled,
    /// `wDev_ProcessFiq`, an entry of the MAC's interrupt, against ours.
    MacInterrupt,
    /// `hal_crypto_clr_key_entry`, against our removal of an interface's last key.
    KeyEnd,
    /// `hal_crypto_clr_key_entry`, then `ic_set_rx_policy`: an access point's key and its rule at its
    /// end, against ours in the other order.
    InterfaceEnd,
    /// `ic_set_rx_policy`, then `ic_set_rx_policy_ubssid_check`: a station's receive rule in a scan,
    /// against ours.
    ScanRule,
    /// `hal_init`'s accesses to the words of the MAC's block that others own, against our write-back
    /// behind the block's reset.
    ForeignWords,
    /// `ic_set_rx_policy`, then `ic_set_rx_policy_ubssid_check`: the end of a station's receive rule,
    /// against ours.
    StationRuleEnd,
    /// `hal_mac_tx_config_edca`, by the one set a queue has with the vendor, against each
    /// interface's own.
    InterfaceEdca,
    /// `hal_set_tx_pti`, a queue's priorities before the coexistence's arbiter.
    TxPriorities,
    /// `hal_set_rx_beacon_pti`, a received beacon's.
    BeaconPriorities,
    /// `hal_set_rx_beacon_time`, its window and time.
    BeaconTime,
    /// `hal_clear_rx_beacon_pti`, their end.
    BeaconPrioritiesCleared,
    /// `systimer_hal_set_alarm_target`, a comparator's load, against ours.
    SystimerTarget,
    /// `rcUpdateRate`, the evaluation of the rate of frames sent alone, against ours.
    RateEvaluated,
    /// `TRC_PER_IS_GOOD`, whether a share is good enough for a faster record, against ours.
    RateGood,
    RateHighest,
    /// `hal_he_set_co_hosted_bss`, the set of BSSIDs an HE network announces, against ours.
    HeCoHosted,
    /// `hal_he_set_multi_bssid`, the set of BSSIDs that the station's network is in, against ours.
    BssidSet,
    /// `hal_he_clr_tid_bitmap`.
    TidClear,
    /// `hal_he_set_tid_bitmap`.
    TidSet,
    /// `hal_mac_set_tb_max_pwr`.
    RuPower,
    /// `hal_he_disable_obss_narrow_bw_ru`.
    NarrowRu,
    /// `dbg_tb_ignore_cca_enable`.
    TbCare,
    /// `hal_he_set_ul_mu`.
    UlMu,
    /// `mac_tx_set_tb`, by which a queue's chain may answer a Trigger, against ours.
    TriggerQueue,
    /// `mac_rxbuf_init`, the walker's configuration and the ring's head, against our publication.
    RingPublished,
    /// `hal_agreement_add_extra_softap_rx_ba`, an access point's receive agreement, against ours.
    SecondBankAdded,
    /// `hal_agreement_del_extra_softap_rx_ba`, its end, against ours.
    SecondBankEnded,
}

impl Paired {
    /// Every pair.
    pub const ALL: [Self; 76] = [
        Self::TsensTempRead,
        Self::OpenI2cXpd,
        Self::OpenI2cXpdResetReleased,
        Self::DisHwSetFreq,
        Self::XpdRf,
        Self::SynthesizerReady,
        Self::SynthesizerSwitch,
        Self::ToneSar,
        Self::PwdetCodeCal,
        Self::IqEstEnable,
        Self::FrequencyTable,
        Self::DcoWhole,
        Self::PbusMemory,
        Self::TxIq,
        Self::MacAddress,
        Self::TsensReadInit,
        Self::TsensPower,
        Self::TxdcPwdet,
        Self::BtTxPwctrl,
        Self::TxdcSearch,
        Self::CrystalDuty,
        Self::DcoXtalDuty,
        Self::DcoRxGainTable,
        Self::RxGainHeard,
        Self::DcoOneStep,
        Self::AmpduDelimiters,
        Self::HeAmpduLength,
        Self::HeLeave,
        Self::HePacketPadding,
        Self::SoundingReport,
        Self::HeRtsThreshold,
        Self::MacQuiet,
        Self::ChainStarted,
        Self::ChainTakenBack,
        Self::ChainOnAir,
        Self::SingleEnded,
        Self::AggregateEnded,
        Self::TxError,
        Self::RtsError,
        Self::MacStart,
        Self::MovePowers,
        Self::MacStop,
        Self::MacTxProgram,
        Self::MacTxProgramTrigger,
        Self::BeaconQueue,
        Self::RxAgreementAdded,
        Self::RxAgreementEnded,
        Self::RxAgreementMoved,
        Self::KeyInstalled,
        Self::MacInterrupt,
        Self::KeyEnd,
        Self::InterfaceEnd,
        Self::ScanRule,
        Self::ForeignWords,
        Self::StationRuleEnd,
        Self::InterfaceEdca,
        Self::TxPriorities,
        Self::BeaconPriorities,
        Self::BeaconTime,
        Self::BeaconPrioritiesCleared,
        Self::SystimerTarget,
        Self::RateEvaluated,
        Self::RateGood,
        Self::RateHighest,
        Self::HeCoHosted,
        Self::BssidSet,
        Self::TidClear,
        Self::TidSet,
        Self::RuPower,
        Self::NarrowRu,
        Self::TbCare,
        Self::UlMu,
        Self::TriggerQueue,
        Self::RingPublished,
        Self::SecondBankAdded,
        Self::SecondBankEnded,
    ];

    /// The pair's name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::TsensTempRead => tsens::PAIR.name,
            Self::OpenI2cXpd => open_i2c::PAIR.name,
            Self::OpenI2cXpdResetReleased => open_i2c::RESET_RELEASED.name,
            Self::DisHwSetFreq => dis_hw_set_freq::PAIR.name,
            Self::XpdRf => xpd_rf::PAIR.name,
            Self::SynthesizerReady => synthesizer_ready::PAIR.name,
            Self::SynthesizerSwitch => synthesizer_ready::SWITCH.name,
            Self::ToneSar => tone_sar::PAIR.name,
            Self::PwdetCodeCal => tone_sar::REFERENCE.name,
            Self::IqEstEnable => iq_est_enable::PAIR.name,
            Self::FrequencyTable => frequency_table::PAIR.name,
            Self::DcoWhole => dco_control::WHOLE.name,
            Self::PbusMemory => pbus_memory::PAIR.name,
            Self::TxIq => tx_iq::PAIR.name,
            Self::MacAddress => mac_address::PAIR.name,
            Self::TsensReadInit => tsens_init::PAIR.name,
            Self::TsensPower => tsens_init::POWER.name,
            Self::TxdcPwdet => txdc_pwdet::PAIR.name,
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.name,
            Self::TxdcSearch => txdc_search::PAIR.name,
            Self::CrystalDuty => crystal_duty::PAIR.name,
            Self::DcoXtalDuty => dco_control::XTAL_DUTY.name,
            Self::DcoRxGainTable => dco_control::RX_GAIN_TABLE.name,
            Self::RxGainHeard => rx_gain_heard::PAIR.name,
            Self::DcoOneStep => dco_control::ONE_STEP.name,
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.name,
            Self::HeAmpduLength => he_ampdu_length::PAIR.name,
            Self::HeLeave => he_leave::PAIR.name,
            Self::HePacketPadding => he_packet_padding::PAIR.name,
            Self::SoundingReport => sounding_report::PAIR.name,
            Self::HeRtsThreshold => he_rts_threshold::PAIR.name,
            Self::MacQuiet => mac_quiet::PAIR.name,
            Self::ChainStarted => chain_started::PAIR.name,
            Self::ChainTakenBack => chain_taken_back::WAITS.name,
            Self::ChainOnAir => chain_taken_back::ON_AIR.name,
            Self::SingleEnded => tx_ended::SINGLE.name,
            Self::AggregateEnded => tx_ended::ENDED_AGGREGATE.name,
            Self::TxError => tx_errors::TX_ERROR.name,
            Self::RtsError => tx_errors::RTS_ERROR.name,
            Self::MacStart => mac_start::PAIR.name,
            Self::MovePowers => move_powers::PAIR.name,
            Self::MacStop => mac_stop::PAIR.name,
            Self::MacTxProgram => mac_tx_program::PAIR.name,
            Self::MacTxProgramTrigger => mac_tx_program::TRIGGER.name,
            Self::BeaconQueue => mac_tx_program::BEACON.name,
            Self::RxAgreementAdded => rx_agreement_added::PAIR.name,
            Self::RxAgreementEnded => rx_agreement_ended::PAIR.name,
            Self::RxAgreementMoved => rx_agreement_moved::PAIR.name,
            Self::KeyInstalled => key_installed::PAIR.name,
            Self::MacInterrupt => mac_interrupt::PAIR.name,
            Self::KeyEnd => key_end::PAIR.name,
            Self::InterfaceEnd => interface_end::PAIR.name,
            Self::ScanRule => scan_rule::PAIR.name,
            Self::ForeignWords => foreign_words::PAIR.name,
            Self::StationRuleEnd => station_rule_end::PAIR.name,
            Self::InterfaceEdca => interface_edca::PAIR.name,
            Self::TxPriorities => coexistence::QUEUE.name,
            Self::BeaconPriorities => coexistence::BEACON.name,
            Self::BeaconTime => coexistence::TIME.name,
            Self::BeaconPrioritiesCleared => coexistence::CLEARED.name,
            Self::SystimerTarget => systimer_target::PAIR.name,
            Self::RateEvaluated => rate_evaluated::PAIR.name,
            Self::RateGood => rate_good::PAIR.name,
            Self::RateHighest => rate_highest::PAIR.name,
            Self::HeCoHosted => he_co_hosted::PAIR.name,
            Self::BssidSet => bssid_set::PAIR.name,
            Self::TidClear => trigger_answers::TID_CLEAR.name,
            Self::TidSet => trigger_answers::TID_SET.name,
            Self::RuPower => trigger_answers::RU_POWER.name,
            Self::NarrowRu => trigger_answers::NARROW_RU.name,
            Self::TbCare => trigger_answers::TB_CARE.name,
            Self::UlMu => trigger_answers::UL_MU.name,
            Self::TriggerQueue => trigger_queue::PAIR.name,
            Self::RingPublished => ring_published::PAIR.name,
            Self::SecondBankAdded => second_bank::ADDED.name,
            Self::SecondBankEnded => second_bank::ENDED.name,
        }
    }

    /// The vendor's function the pair holds.
    pub const fn vendor(self) -> &'static str {
        match self {
            Self::TsensTempRead => tsens::PAIR.vendor,
            Self::OpenI2cXpd => open_i2c::PAIR.vendor,
            Self::OpenI2cXpdResetReleased => open_i2c::RESET_RELEASED.vendor,
            Self::DisHwSetFreq => dis_hw_set_freq::PAIR.vendor,
            Self::XpdRf => xpd_rf::PAIR.vendor,
            Self::SynthesizerReady => synthesizer_ready::PAIR.vendor,
            Self::SynthesizerSwitch => synthesizer_ready::SWITCH.vendor,
            Self::ToneSar => tone_sar::PAIR.vendor,
            Self::PwdetCodeCal => tone_sar::REFERENCE.vendor,
            Self::IqEstEnable => iq_est_enable::PAIR.vendor,
            Self::FrequencyTable => frequency_table::PAIR.vendor,
            Self::DcoWhole => dco_control::WHOLE.vendor,
            Self::PbusMemory => pbus_memory::PAIR.vendor,
            Self::TxIq => tx_iq::PAIR.vendor,
            Self::MacAddress => mac_address::PAIR.vendor,
            Self::TsensReadInit => tsens_init::PAIR.vendor,
            Self::TsensPower => tsens_init::POWER.vendor,
            Self::TxdcPwdet => txdc_pwdet::PAIR.vendor,
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.vendor,
            Self::TxdcSearch => txdc_search::PAIR.vendor,
            Self::CrystalDuty => crystal_duty::PAIR.vendor,
            Self::DcoXtalDuty => dco_control::XTAL_DUTY.vendor,
            Self::DcoRxGainTable => dco_control::RX_GAIN_TABLE.vendor,
            Self::RxGainHeard => rx_gain_heard::PAIR.vendor,
            Self::DcoOneStep => dco_control::ONE_STEP.vendor,
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.vendor,
            Self::HeAmpduLength => he_ampdu_length::PAIR.vendor,
            Self::HeLeave => he_leave::PAIR.vendor,
            Self::HePacketPadding => he_packet_padding::PAIR.vendor,
            Self::SoundingReport => sounding_report::PAIR.vendor,
            Self::HeRtsThreshold => he_rts_threshold::PAIR.vendor,
            Self::MacQuiet => mac_quiet::PAIR.vendor,
            Self::ChainStarted => chain_started::PAIR.vendor,
            Self::ChainTakenBack => chain_taken_back::WAITS.vendor,
            Self::ChainOnAir => chain_taken_back::ON_AIR.vendor,
            Self::SingleEnded => tx_ended::SINGLE.vendor,
            Self::AggregateEnded => tx_ended::ENDED_AGGREGATE.vendor,
            Self::TxError => tx_errors::TX_ERROR.vendor,
            Self::RtsError => tx_errors::RTS_ERROR.vendor,
            Self::MacStart => mac_start::PAIR.vendor,
            Self::MovePowers => move_powers::PAIR.vendor,
            Self::MacStop => mac_stop::PAIR.vendor,
            Self::MacTxProgram => mac_tx_program::PAIR.vendor,
            Self::MacTxProgramTrigger => mac_tx_program::TRIGGER.vendor,
            Self::BeaconQueue => mac_tx_program::BEACON.vendor,
            Self::RxAgreementAdded => rx_agreement_added::PAIR.vendor,
            Self::RxAgreementEnded => rx_agreement_ended::PAIR.vendor,
            Self::RxAgreementMoved => rx_agreement_moved::PAIR.vendor,
            Self::KeyInstalled => key_installed::PAIR.vendor,
            Self::MacInterrupt => mac_interrupt::PAIR.vendor,
            Self::KeyEnd => key_end::PAIR.vendor,
            Self::InterfaceEnd => interface_end::PAIR.vendor,
            Self::ScanRule => scan_rule::PAIR.vendor,
            Self::ForeignWords => foreign_words::PAIR.vendor,
            Self::StationRuleEnd => station_rule_end::PAIR.vendor,
            Self::InterfaceEdca => interface_edca::PAIR.vendor,
            Self::TxPriorities => coexistence::QUEUE.vendor,
            Self::BeaconPriorities => coexistence::BEACON.vendor,
            Self::BeaconTime => coexistence::TIME.vendor,
            Self::BeaconPrioritiesCleared => coexistence::CLEARED.vendor,
            Self::SystimerTarget => systimer_target::PAIR.vendor,
            Self::RateEvaluated => rate_evaluated::PAIR.vendor,
            Self::RateGood => rate_good::PAIR.vendor,
            Self::RateHighest => rate_highest::PAIR.vendor,
            Self::HeCoHosted => he_co_hosted::PAIR.vendor,
            Self::BssidSet => bssid_set::PAIR.vendor,
            Self::TidClear => trigger_answers::TID_CLEAR.vendor,
            Self::TidSet => trigger_answers::TID_SET.vendor,
            Self::RuPower => trigger_answers::RU_POWER.vendor,
            Self::NarrowRu => trigger_answers::NARROW_RU.vendor,
            Self::TbCare => trigger_answers::TB_CARE.vendor,
            Self::UlMu => trigger_answers::UL_MU.vendor,
            Self::TriggerQueue => trigger_queue::PAIR.vendor,
            Self::RingPublished => ring_published::PAIR.vendor,
            Self::SecondBankAdded => second_bank::ADDED.vendor,
            Self::SecondBankEnded => second_bank::ENDED.vendor,
        }
    }

    /// The pair as it stands in a whole run, where its expectation does.
    pub const fn standing(self) -> Option<Standing> {
        match self {
            Self::TsensTempRead => tsens::PAIR.standing_before(&tsens::BEFORE_A_PASS),
            Self::OpenI2cXpd => open_i2c::PAIR.standing(),
            Self::OpenI2cXpdResetReleased => open_i2c::RESET_RELEASED.standing(),
            Self::DisHwSetFreq => dis_hw_set_freq::PAIR.standing(),
            Self::XpdRf => xpd_rf::PAIR.standing(),
            Self::SynthesizerReady => synthesizer_ready::PAIR.standing(),
            Self::SynthesizerSwitch => synthesizer_ready::SWITCH.standing(),
            Self::ToneSar => tone_sar::PAIR.standing(),
            Self::PwdetCodeCal => tone_sar::REFERENCE.standing(),
            Self::IqEstEnable => iq_est_enable::PAIR.standing(),
            Self::FrequencyTable => frequency_table::PAIR.standing(),
            Self::DcoWhole => dco_control::WHOLE.standing(),
            Self::PbusMemory => pbus_memory::PAIR.standing(),
            Self::TxIq => tx_iq::PAIR.standing(),
            Self::MacAddress => mac_address::PAIR.standing(),
            Self::TsensReadInit => {
                tsens_init::PAIR.standing_before(&tsens_init::BEFORE_A_REGISTRATION)
            }
            Self::TsensPower => tsens_init::POWER.standing_before(&tsens_init::BEFORE_A_WAKE),
            Self::TxdcPwdet => txdc_pwdet::PAIR.standing(),
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.standing(),
            Self::TxdcSearch => txdc_search::PAIR.standing(),
            Self::CrystalDuty => crystal_duty::PAIR.standing(),
            Self::DcoXtalDuty => dco_control::XTAL_DUTY.standing(),
            Self::DcoRxGainTable => dco_control::RX_GAIN_TABLE.standing(),
            Self::RxGainHeard => rx_gain_heard::PAIR.standing(),
            Self::DcoOneStep => dco_control::ONE_STEP.standing(),
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.standing(),
            Self::HeAmpduLength => he_ampdu_length::PAIR.standing(),
            Self::HeLeave => he_leave::PAIR.standing(),
            Self::HePacketPadding => he_packet_padding::PAIR.standing(),
            Self::SoundingReport => sounding_report::PAIR.standing(),
            Self::HeRtsThreshold => he_rts_threshold::PAIR.standing(),
            Self::MacQuiet => mac_quiet::PAIR.standing(),
            Self::ChainStarted => chain_started::PAIR.standing(),
            Self::ChainTakenBack => chain_taken_back::WAITS.standing(),
            Self::ChainOnAir => chain_taken_back::ON_AIR.standing(),
            Self::SingleEnded => tx_ended::SINGLE.standing(),
            Self::AggregateEnded => tx_ended::ENDED_AGGREGATE.standing(),
            Self::TxError => tx_errors::TX_ERROR.standing(),
            Self::RtsError => tx_errors::RTS_ERROR.standing(),
            Self::MacStart => mac_start::PAIR.standing(),
            Self::MovePowers => move_powers::PAIR.standing(),
            Self::MacStop => mac_stop::PAIR.standing(),
            Self::MacTxProgram => mac_tx_program::PAIR.standing(),
            Self::MacTxProgramTrigger => mac_tx_program::TRIGGER.standing(),
            Self::BeaconQueue => mac_tx_program::BEACON.standing(),
            Self::RxAgreementAdded => rx_agreement_added::PAIR.standing(),
            Self::RxAgreementEnded => rx_agreement_ended::PAIR.standing(),
            Self::RxAgreementMoved => rx_agreement_moved::PAIR.standing(),
            Self::KeyInstalled => key_installed::PAIR.standing(),
            Self::MacInterrupt => mac_interrupt::PAIR.standing(),
            Self::KeyEnd => key_end::PAIR.standing(),
            Self::InterfaceEnd => interface_end::PAIR.standing(),
            Self::ScanRule => scan_rule::PAIR.standing(),
            Self::ForeignWords => foreign_words::PAIR.standing(),
            Self::StationRuleEnd => station_rule_end::PAIR.standing(),
            Self::InterfaceEdca => interface_edca::PAIR.standing(),
            Self::TxPriorities => coexistence::QUEUE.standing(),
            Self::BeaconPriorities => coexistence::BEACON.standing(),
            Self::BeaconTime => coexistence::TIME.standing(),
            Self::BeaconPrioritiesCleared => coexistence::CLEARED.standing(),
            Self::SystimerTarget => systimer_target::PAIR.standing(),
            Self::RateEvaluated => rate_evaluated::PAIR.standing(),
            Self::RateGood => rate_good::PAIR.standing(),
            Self::RateHighest => rate_highest::PAIR.standing(),
            Self::HeCoHosted => he_co_hosted::PAIR.standing(),
            Self::BssidSet => bssid_set::PAIR.standing(),
            Self::TidClear => trigger_answers::TID_CLEAR.standing(),
            Self::TidSet => trigger_answers::TID_SET.standing(),
            Self::RuPower => trigger_answers::RU_POWER.standing(),
            Self::NarrowRu => trigger_answers::NARROW_RU.standing(),
            Self::TbCare => trigger_answers::TB_CARE.standing(),
            Self::UlMu => trigger_answers::UL_MU.standing(),
            Self::TriggerQueue => trigger_queue::PAIR.standing(),
            Self::RingPublished => ring_published::PAIR.standing(),
            Self::SecondBankAdded => second_bank::ADDED.standing(),
            Self::SecondBankEnded => second_bank::ENDED.standing(),
        }
    }

    /// The stated differences, counted.
    pub const fn differences(self) -> usize {
        match self {
            Self::TsensTempRead => tsens::PAIR.differences.len(),
            Self::OpenI2cXpd => open_i2c::PAIR.differences.len(),
            Self::OpenI2cXpdResetReleased => open_i2c::RESET_RELEASED.differences.len(),
            Self::DisHwSetFreq => dis_hw_set_freq::PAIR.differences.len(),
            Self::XpdRf => xpd_rf::PAIR.differences.len(),
            Self::SynthesizerReady => synthesizer_ready::PAIR.differences.len(),
            Self::SynthesizerSwitch => synthesizer_ready::SWITCH.differences.len(),
            Self::ToneSar => tone_sar::PAIR.differences.len(),
            Self::PwdetCodeCal => tone_sar::REFERENCE.differences.len(),
            Self::IqEstEnable => iq_est_enable::PAIR.differences.len(),
            Self::FrequencyTable => frequency_table::PAIR.differences.len(),
            Self::DcoWhole => dco_control::WHOLE.differences.len(),
            Self::PbusMemory => pbus_memory::PAIR.differences.len(),
            Self::TxIq => tx_iq::PAIR.differences.len(),
            Self::MacAddress => mac_address::PAIR.differences.len(),
            Self::TsensReadInit => tsens_init::PAIR.differences.len(),
            Self::TsensPower => tsens_init::POWER.differences.len(),
            Self::TxdcPwdet => txdc_pwdet::PAIR.differences.len(),
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.differences.len(),
            Self::TxdcSearch => txdc_search::PAIR.differences.len(),
            Self::CrystalDuty => crystal_duty::PAIR.differences.len(),
            Self::DcoXtalDuty => dco_control::XTAL_DUTY.differences.len(),
            Self::DcoRxGainTable => dco_control::RX_GAIN_TABLE.differences.len(),
            Self::RxGainHeard => rx_gain_heard::PAIR.differences.len(),
            Self::DcoOneStep => dco_control::ONE_STEP.differences.len(),
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.differences.len(),
            Self::HeAmpduLength => he_ampdu_length::PAIR.differences.len(),
            Self::HeLeave => he_leave::PAIR.differences.len(),
            Self::HePacketPadding => he_packet_padding::PAIR.differences.len(),
            Self::SoundingReport => sounding_report::PAIR.differences.len(),
            Self::HeRtsThreshold => he_rts_threshold::PAIR.differences.len(),
            Self::MacQuiet => mac_quiet::PAIR.differences.len(),
            Self::ChainStarted => chain_started::PAIR.differences.len(),
            Self::ChainTakenBack => chain_taken_back::WAITS.differences.len(),
            Self::ChainOnAir => chain_taken_back::ON_AIR.differences.len(),
            Self::SingleEnded => tx_ended::SINGLE.differences.len(),
            Self::AggregateEnded => tx_ended::ENDED_AGGREGATE.differences.len(),
            Self::TxError => tx_errors::TX_ERROR.differences.len(),
            Self::RtsError => tx_errors::RTS_ERROR.differences.len(),
            Self::MacStart => mac_start::PAIR.differences.len(),
            Self::MovePowers => move_powers::PAIR.differences.len(),
            Self::MacStop => mac_stop::PAIR.differences.len(),
            Self::MacTxProgram => mac_tx_program::PAIR.differences.len(),
            Self::MacTxProgramTrigger => mac_tx_program::TRIGGER.differences.len(),
            Self::BeaconQueue => mac_tx_program::BEACON.differences.len(),
            Self::RxAgreementAdded => rx_agreement_added::PAIR.differences.len(),
            Self::RxAgreementEnded => rx_agreement_ended::PAIR.differences.len(),
            Self::RxAgreementMoved => rx_agreement_moved::PAIR.differences.len(),
            Self::KeyInstalled => key_installed::PAIR.differences.len(),
            Self::MacInterrupt => mac_interrupt::PAIR.differences.len(),
            Self::KeyEnd => key_end::PAIR.differences.len(),
            Self::InterfaceEnd => interface_end::PAIR.differences.len(),
            Self::ScanRule => scan_rule::PAIR.differences.len(),
            Self::ForeignWords => foreign_words::PAIR.differences.len(),
            Self::StationRuleEnd => station_rule_end::PAIR.differences.len(),
            Self::InterfaceEdca => interface_edca::PAIR.differences.len(),
            Self::TxPriorities => coexistence::QUEUE.differences.len(),
            Self::BeaconPriorities => coexistence::BEACON.differences.len(),
            Self::BeaconTime => coexistence::TIME.differences.len(),
            Self::BeaconPrioritiesCleared => coexistence::CLEARED.differences.len(),
            Self::SystimerTarget => systimer_target::PAIR.differences.len(),
            Self::RateEvaluated => rate_evaluated::PAIR.differences.len(),
            Self::RateGood => rate_good::PAIR.differences.len(),
            Self::RateHighest => rate_highest::PAIR.differences.len(),
            Self::HeCoHosted => he_co_hosted::PAIR.differences.len(),
            Self::BssidSet => bssid_set::PAIR.differences.len(),
            Self::TidClear => trigger_answers::TID_CLEAR.differences.len(),
            Self::TidSet => trigger_answers::TID_SET.differences.len(),
            Self::RuPower => trigger_answers::RU_POWER.differences.len(),
            Self::NarrowRu => trigger_answers::NARROW_RU.differences.len(),
            Self::TbCare => trigger_answers::TB_CARE.differences.len(),
            Self::UlMu => trigger_answers::UL_MU.differences.len(),
            Self::TriggerQueue => trigger_queue::PAIR.differences.len(),
            Self::RingPublished => ring_published::PAIR.differences.len(),
            Self::SecondBankAdded => second_bank::ADDED.differences.len(),
            Self::SecondBankEnded => second_bank::ENDED.differences.len(),
        }
    }

    /// What its runs begin from.
    pub const fn starts(self) -> Starts {
        match self {
            Self::TsensTempRead => tsens::PAIR.starts,
            Self::OpenI2cXpd => open_i2c::PAIR.starts,
            Self::OpenI2cXpdResetReleased => open_i2c::RESET_RELEASED.starts,
            Self::DisHwSetFreq => dis_hw_set_freq::PAIR.starts,
            Self::XpdRf => xpd_rf::PAIR.starts,
            Self::SynthesizerReady => synthesizer_ready::PAIR.starts,
            Self::SynthesizerSwitch => synthesizer_ready::SWITCH.starts,
            Self::ToneSar => tone_sar::PAIR.starts,
            Self::PwdetCodeCal => tone_sar::REFERENCE.starts,
            Self::IqEstEnable => iq_est_enable::PAIR.starts,
            Self::FrequencyTable => frequency_table::PAIR.starts,
            Self::DcoWhole => dco_control::WHOLE.starts,
            Self::PbusMemory => pbus_memory::PAIR.starts,
            Self::TxIq => tx_iq::PAIR.starts,
            Self::MacAddress => mac_address::PAIR.starts,
            Self::TsensReadInit => tsens_init::PAIR.starts,
            Self::TsensPower => tsens_init::POWER.starts,
            Self::TxdcPwdet => txdc_pwdet::PAIR.starts,
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.starts,
            Self::TxdcSearch => txdc_search::PAIR.starts,
            Self::CrystalDuty => crystal_duty::PAIR.starts,
            Self::DcoXtalDuty => dco_control::XTAL_DUTY.starts,
            Self::DcoRxGainTable => dco_control::RX_GAIN_TABLE.starts,
            Self::RxGainHeard => rx_gain_heard::PAIR.starts,
            Self::DcoOneStep => dco_control::ONE_STEP.starts,
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.starts,
            Self::HeAmpduLength => he_ampdu_length::PAIR.starts,
            Self::HeLeave => he_leave::PAIR.starts,
            Self::HePacketPadding => he_packet_padding::PAIR.starts,
            Self::SoundingReport => sounding_report::PAIR.starts,
            Self::HeRtsThreshold => he_rts_threshold::PAIR.starts,
            Self::MacQuiet => mac_quiet::PAIR.starts,
            Self::ChainStarted => chain_started::PAIR.starts,
            Self::ChainTakenBack => chain_taken_back::WAITS.starts,
            Self::ChainOnAir => chain_taken_back::ON_AIR.starts,
            Self::SingleEnded => tx_ended::SINGLE.starts,
            Self::AggregateEnded => tx_ended::ENDED_AGGREGATE.starts,
            Self::TxError => tx_errors::TX_ERROR.starts,
            Self::RtsError => tx_errors::RTS_ERROR.starts,
            Self::MacStart => mac_start::PAIR.starts,
            Self::MovePowers => move_powers::PAIR.starts,
            Self::MacStop => mac_stop::PAIR.starts,
            Self::MacTxProgram => mac_tx_program::PAIR.starts,
            Self::MacTxProgramTrigger => mac_tx_program::TRIGGER.starts,
            Self::BeaconQueue => mac_tx_program::BEACON.starts,
            Self::RxAgreementAdded => rx_agreement_added::PAIR.starts,
            Self::RxAgreementEnded => rx_agreement_ended::PAIR.starts,
            Self::RxAgreementMoved => rx_agreement_moved::PAIR.starts,
            Self::KeyInstalled => key_installed::PAIR.starts,
            Self::MacInterrupt => mac_interrupt::PAIR.starts,
            Self::KeyEnd => key_end::PAIR.starts,
            Self::InterfaceEnd => interface_end::PAIR.starts,
            Self::ScanRule => scan_rule::PAIR.starts,
            Self::ForeignWords => foreign_words::PAIR.starts,
            Self::StationRuleEnd => station_rule_end::PAIR.starts,
            Self::InterfaceEdca => interface_edca::PAIR.starts,
            Self::TxPriorities => coexistence::QUEUE.starts,
            Self::BeaconPriorities => coexistence::BEACON.starts,
            Self::BeaconTime => coexistence::TIME.starts,
            Self::BeaconPrioritiesCleared => coexistence::CLEARED.starts,
            Self::SystimerTarget => systimer_target::PAIR.starts,
            Self::RateEvaluated => rate_evaluated::PAIR.starts,
            Self::RateGood => rate_good::PAIR.starts,
            Self::RateHighest => rate_highest::PAIR.starts,
            Self::HeCoHosted => he_co_hosted::PAIR.starts,
            Self::BssidSet => bssid_set::PAIR.starts,
            Self::TidClear => trigger_answers::TID_CLEAR.starts,
            Self::TidSet => trigger_answers::TID_SET.starts,
            Self::RuPower => trigger_answers::RU_POWER.starts,
            Self::NarrowRu => trigger_answers::NARROW_RU.starts,
            Self::TbCare => trigger_answers::TB_CARE.starts,
            Self::UlMu => trigger_answers::UL_MU.starts,
            Self::TriggerQueue => trigger_queue::PAIR.starts,
            Self::RingPublished => ring_published::PAIR.starts,
            Self::SecondBankAdded => second_bank::ADDED.starts,
            Self::SecondBankEnded => second_bank::ENDED.starts,
        }
    }

    /// How the vendor's side of the pair starts.
    pub const fn start(self) -> Start {
        match self {
            Self::TsensTempRead => tsens::PAIR.start,
            Self::OpenI2cXpd => open_i2c::PAIR.start,
            Self::OpenI2cXpdResetReleased => open_i2c::RESET_RELEASED.start,
            Self::DisHwSetFreq => dis_hw_set_freq::PAIR.start,
            Self::XpdRf => xpd_rf::PAIR.start,
            Self::SynthesizerReady => synthesizer_ready::PAIR.start,
            Self::SynthesizerSwitch => synthesizer_ready::SWITCH.start,
            Self::ToneSar => tone_sar::PAIR.start,
            Self::PwdetCodeCal => tone_sar::REFERENCE.start,
            Self::IqEstEnable => iq_est_enable::PAIR.start,
            Self::FrequencyTable => frequency_table::PAIR.start,
            Self::DcoWhole => dco_control::WHOLE.start,
            Self::PbusMemory => pbus_memory::PAIR.start,
            Self::TxIq => tx_iq::PAIR.start,
            Self::MacAddress => mac_address::PAIR.start,
            Self::TsensReadInit => tsens_init::PAIR.start,
            Self::TsensPower => tsens_init::POWER.start,
            Self::TxdcPwdet => txdc_pwdet::PAIR.start,
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.start,
            Self::TxdcSearch => txdc_search::PAIR.start,
            Self::CrystalDuty => crystal_duty::PAIR.start,
            Self::DcoXtalDuty => dco_control::XTAL_DUTY.start,
            Self::DcoRxGainTable => dco_control::RX_GAIN_TABLE.start,
            Self::RxGainHeard => rx_gain_heard::PAIR.start,
            Self::DcoOneStep => dco_control::ONE_STEP.start,
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.start,
            Self::HeAmpduLength => he_ampdu_length::PAIR.start,
            Self::HeLeave => he_leave::PAIR.start,
            Self::HePacketPadding => he_packet_padding::PAIR.start,
            Self::SoundingReport => sounding_report::PAIR.start,
            Self::HeRtsThreshold => he_rts_threshold::PAIR.start,
            Self::MacQuiet => mac_quiet::PAIR.start,
            Self::ChainStarted => chain_started::PAIR.start,
            Self::ChainTakenBack => chain_taken_back::WAITS.start,
            Self::ChainOnAir => chain_taken_back::ON_AIR.start,
            Self::SingleEnded => tx_ended::SINGLE.start,
            Self::AggregateEnded => tx_ended::ENDED_AGGREGATE.start,
            Self::TxError => tx_errors::TX_ERROR.start,
            Self::RtsError => tx_errors::RTS_ERROR.start,
            Self::MacStart => mac_start::PAIR.start,
            Self::MovePowers => move_powers::PAIR.start,
            Self::MacStop => mac_stop::PAIR.start,
            Self::MacTxProgram => mac_tx_program::PAIR.start,
            Self::MacTxProgramTrigger => mac_tx_program::TRIGGER.start,
            Self::BeaconQueue => mac_tx_program::BEACON.start,
            Self::RxAgreementAdded => rx_agreement_added::PAIR.start,
            Self::RxAgreementEnded => rx_agreement_ended::PAIR.start,
            Self::RxAgreementMoved => rx_agreement_moved::PAIR.start,
            Self::KeyInstalled => key_installed::PAIR.start,
            Self::MacInterrupt => mac_interrupt::PAIR.start,
            Self::KeyEnd => key_end::PAIR.start,
            Self::InterfaceEnd => interface_end::PAIR.start,
            Self::ScanRule => scan_rule::PAIR.start,
            Self::ForeignWords => foreign_words::PAIR.start,
            Self::StationRuleEnd => station_rule_end::PAIR.start,
            Self::InterfaceEdca => interface_edca::PAIR.start,
            Self::TxPriorities => coexistence::QUEUE.start,
            Self::BeaconPriorities => coexistence::BEACON.start,
            Self::BeaconTime => coexistence::TIME.start,
            Self::BeaconPrioritiesCleared => coexistence::CLEARED.start,
            Self::SystimerTarget => systimer_target::PAIR.start,
            Self::RateEvaluated => rate_evaluated::PAIR.start,
            Self::RateGood => rate_good::PAIR.start,
            Self::RateHighest => rate_highest::PAIR.start,
            Self::HeCoHosted => he_co_hosted::PAIR.start,
            Self::BssidSet => bssid_set::PAIR.start,
            Self::TidClear => trigger_answers::TID_CLEAR.start,
            Self::TidSet => trigger_answers::TID_SET.start,
            Self::RuPower => trigger_answers::RU_POWER.start,
            Self::NarrowRu => trigger_answers::NARROW_RU.start,
            Self::TbCare => trigger_answers::TB_CARE.start,
            Self::UlMu => trigger_answers::UL_MU.start,
            Self::TriggerQueue => trigger_queue::PAIR.start,
            Self::RingPublished => ring_published::PAIR.start,
            Self::SecondBankAdded => second_bank::ADDED.start,
            Self::SecondBankEnded => second_bank::ENDED.start,
        }
    }

    /// Run every case of the pair over `image` (its start's) and report it:
    /// the text, how many cases did not hold, and how many it has.
    ///
    /// # Errors
    ///
    /// The image does not hold what the pair names ([`Pair::run`]).
    pub fn report(
        self,
        image: &Image,
        functions: (Option<Address<Space>>, Address<Space>),
        hold: Option<Address<Space>>,
    ) -> Result<(String, usize, usize), String> {
        match self {
            Self::TsensTempRead => report(&tsens::PAIR, image, functions, hold, |case| {
                format!("DAC {} code {}", case.dac, case.code)
            }),
            Self::OpenI2cXpd => report(&open_i2c::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::OpenI2cXpdResetReleased => {
                report(&open_i2c::RESET_RELEASED, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::DisHwSetFreq => report(&dis_hw_set_freq::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::XpdRf => report(&xpd_rf::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::SynthesizerReady => {
                report(&synthesizer_ready::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::SynthesizerSwitch => {
                report(&synthesizer_ready::SWITCH, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::ToneSar => report(&tone_sar::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::PwdetCodeCal => report(&tone_sar::REFERENCE, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::IqEstEnable => report(&iq_est_enable::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::FrequencyTable => {
                report(&frequency_table::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::DcoWhole => report(&dco_control::WHOLE, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::PbusMemory => report(&pbus_memory::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TxIq => report(&tx_iq::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MacAddress => report(&mac_address::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TsensReadInit => report(&tsens_init::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TsensPower => report(&tsens_init::POWER, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TxdcPwdet => report(&txdc_pwdet::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::BtTxPwctrl => report(&bt_tx_pwctrl::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TxdcSearch => report(&txdc_search::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::CrystalDuty => report(&crystal_duty::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::DcoXtalDuty => report(&dco_control::XTAL_DUTY, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::DcoRxGainTable => report(
                &dco_control::RX_GAIN_TABLE,
                image,
                functions,
                hold,
                |case| format!("{case:?}"),
            ),
            Self::RxGainHeard => report(&rx_gain_heard::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::DcoOneStep => report(&dco_control::ONE_STEP, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::AmpduDelimiters => {
                report(&ampdu_delimiters::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::HeAmpduLength => report(&he_ampdu_length::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::HeLeave => report(&he_leave::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::HePacketPadding => {
                report(&he_packet_padding::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::SoundingReport => {
                report(&sounding_report::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::HeRtsThreshold => {
                report(&he_rts_threshold::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::MacQuiet => report(&mac_quiet::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::ChainStarted => report(&chain_started::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::ChainTakenBack => {
                report(&chain_taken_back::WAITS, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::ChainOnAir => report(&chain_taken_back::ON_AIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::SingleEnded => report(&tx_ended::SINGLE, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::AggregateEnded => {
                report(&tx_ended::ENDED_AGGREGATE, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::TxError => report(&tx_errors::TX_ERROR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::RtsError => report(&tx_errors::RTS_ERROR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MacStart => report(&mac_start::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MovePowers => report(&move_powers::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MacStop => report(&mac_stop::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MacTxProgram => report(&mac_tx_program::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MacTxProgramTrigger => {
                report(&mac_tx_program::TRIGGER, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::BeaconQueue => report(&mac_tx_program::BEACON, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::RxAgreementAdded => {
                report(&rx_agreement_added::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::RxAgreementEnded => {
                report(&rx_agreement_ended::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::RxAgreementMoved => {
                report(&rx_agreement_moved::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::KeyInstalled => report(&key_installed::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MacInterrupt => report(&mac_interrupt::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::KeyEnd => report(&key_end::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::InterfaceEnd => report(&interface_end::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::ScanRule => report(&scan_rule::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::ForeignWords => report(&foreign_words::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::StationRuleEnd => {
                report(&station_rule_end::PAIR, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::TxPriorities => report(&coexistence::QUEUE, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::BeaconPriorities => {
                report(&coexistence::BEACON, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::BeaconTime => report(&coexistence::TIME, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::BeaconPrioritiesCleared => {
                report(&coexistence::CLEARED, image, functions, hold, |case| {
                    format!("{case:?}")
                })
            }
            Self::InterfaceEdca => report(&interface_edca::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::SystimerTarget => {
                report(&systimer_target::PAIR, image, functions, hold, |case| {
                    format!("{case:x?}")
                })
            }
            Self::RateEvaluated => report(&rate_evaluated::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::RateGood => report(&rate_good::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::RateHighest => report(&rate_highest::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TriggerQueue => report(&trigger_queue::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::UlMu => report(&trigger_answers::UL_MU, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TbCare => report(&trigger_answers::TB_CARE, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::NarrowRu => report(
                &trigger_answers::NARROW_RU,
                image,
                functions,
                hold,
                |case| format!("{case:?}"),
            ),
            Self::RuPower => report(&trigger_answers::RU_POWER, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TidSet => report(&trigger_answers::TID_SET, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TidClear => report(
                &trigger_answers::TID_CLEAR,
                image,
                functions,
                hold,
                |case| format!("{case:?}"),
            ),
            Self::BssidSet => report(&bssid_set::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::HeCoHosted => report(&he_co_hosted::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::RingPublished => report(&ring_published::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::SecondBankAdded => report(&second_bank::ADDED, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::SecondBankEnded => report(&second_bank::ENDED, image, functions, hold, |case| {
                format!("{case:?}")
            }),
        }
    }
}

/// `pair`'s cases run and printed: per case whether it holds, and where
/// it does not, each side's steps and the expectation; and the weak
/// functions the vendor's side called, over every case.
fn report<C: Copy>(
    pair: &Pair<C>,
    image: &Image,
    functions: (Option<Address<Space>>, Address<Space>),
    hold: Option<Address<Space>>,
    label: impl Fn(&C) -> String,
) -> Result<(String, usize, usize), String> {
    let mut out = format!(
        "pair {}: vendor {}, ours {}, start {:?}, answered {:?}, {} stated differences: {}\n",
        pair.name,
        pair.vendor,
        pair.ours,
        pair.start,
        pair.answered,
        pair.differences.len(),
        pair.differences.join("; ")
    );
    let runs = pair.cases.len().saturating_mul(pair.starts.fills().len());
    let mut parted = 0_usize;
    let mut weak = std::collections::BTreeSet::new();
    let starts = pair
        .cases
        .iter()
        .flat_map(|case| pair.starts.fills().iter().map(move |fill| (case, *fill)));
    for (case, fill) in starts {
        let mut ran = pair.run(image, functions, hold, (*case, fill))?;
        weak.append(&mut ran.weak);
        let outcome = ran.outcome();
        if outcome != Outcome::Holds {
            parted = parted.saturating_add(1);
        }
        out.push_str(&format!(
            "  case {} from {fill:#010x}: {} (ours {:?}, vendor {:?}, {} steps)\n",
            label(case),
            match outcome {
                Outcome::Holds => "holds",
                Outcome::Parts => "PARTS",
                Outcome::Stopped => "STOPPED",
            },
            ran.ours_end,
            ran.vendor_end,
            ran.vendor.len()
        ));
        if outcome != Outcome::Holds {
            for (side, steps) in [
                ("vendor", &ran.vendor),
                ("ours", &ran.ours),
                ("expected", &ran.expected),
            ] {
                out.push_str(&format!("    {side}:\n"));
                for step in steps {
                    out.push_str(&format!("      {}\n", step.text()));
                }
            }
        }
    }
    out.push_str(&format!(
        "  {} of {} cases hold\n",
        runs.saturating_sub(parted),
        runs
    ));
    out.push_str(&crate::report::weak(&weak, &|at| {
        image.function_at(at).map(|function| function.name.as_str())
    }));
    Ok((out, parted, runs))
}

/// What a pair expects of one call in a whole run.
#[derive(Clone, Copy, Debug)]
pub enum InRun {
    /// From the call's steps alone.
    Call(fn(&[Step]) -> Vec<Step>),
    /// From what every word held as the run began as well.
    Start(fn(u32, &[Step]) -> Vec<Step>, u32),
}

impl InRun {
    /// Of ours, where the vendor made `steps`.
    pub fn of(&self, steps: &[Step]) -> Vec<Step> {
        match *self {
            Self::Call(expected) => expected(steps),
            Self::Start(expected, fill) => expected(fill, steps),
        }
    }

    /// In a run whose words began as `fill`.
    const fn begun(self, fill: u32) -> Self {
        match self {
            Self::Call(_) => self,
            Self::Start(expected, _) => Self::Start(expected, fill),
        }
    }
}

/// A pair as it stands in a whole run: its name, and what it expects of
/// ours at each call of its function, from the vendor's steps there.
#[derive(Clone, Copy, Debug)]
pub struct Standing {
    pub name: &'static str,
    pub expected: InRun,
    /// The run in which ours makes the operation before the compared part; none for a pair whose
    /// operation stands in ours where it stands in the vendor's.
    pub before: Option<&'static Before>,
}

/// An operation of a pair's that ours makes at another place of a whole run, by decision: not where
/// the vendor calls its function, but before the part that is compared. There the pair's
/// expectation is held against what ours made before that part, and at the vendor's call ours is
/// to make nothing.
#[derive(Debug, Eq, PartialEq)]
pub struct Before {
    /// The vendor's function whose run it is: the last call of the pair's function there.
    pub run: &'static str,
    /// Where ours makes it, as a report names it.
    pub place: &'static str,
}

/// The pairs that stand in a whole run over `image`, whose words began as `fill`, each by the first
/// address of its vendor's function: the calls the run marks
/// ([`run::Calls::paired`]).
pub fn standing(image: &Image, fill: u32) -> Vec<(Address<Space>, Standing)> {
    Paired::ALL
        .iter()
        .filter_map(|pair| image.function(pair.vendor()).zip(pair.standing()))
        .map(|(at, standing)| {
            let expected = standing.expected.begun(fill);
            (
                at,
                Standing {
                    expected,
                    ..standing
                },
            )
        })
        .collect()
}

/// One call of a pair's vendor function in a record: the entries of its
/// call's mark and its return's, and the pair.
#[derive(Clone, Copy, Debug)]
pub struct Extent {
    pub begins: EntryIndex,
    pub ends: EntryIndex,
    pub pair: Standing,
    /// Whether ours makes it before the compared part.
    pub before: Option<&'static Before>,
}

impl Extent {
    /// Whether the record's entry `at` lies inside the call.
    pub const fn holds(&self, at: EntryIndex) -> bool {
        at.get() > self.begins.get() && at.get() < self.ends.get()
    }

    /// Whether `other` is a call made inside this one.
    pub fn encloses(&self, other: &Self) -> bool {
        self.begins < other.begins && other.begins < self.ends
    }
}

/// Each call of a function of `standing` that `entries` marks: from its
/// [`Mark::PairedBegan`] to its [`Mark::PairedEnded`]. A call whose return
/// the record does not hold runs to the record's end.
///
/// `run` is the vendor's function that the record is of: a pair whose operation stands before that
/// run's compared part in ours has its last call there marked so.
pub fn extents(
    entries: &[Entry<Mark>],
    standing: &[(Address<Space>, Standing)],
    run: &str,
) -> Vec<Extent> {
    let mut out: Vec<Extent> = Vec::new();
    // The calls that did not return, the innermost last: a call may lie in
    // another's. The record's order is that of their beginnings.
    let mut open: Vec<usize> = Vec::new();
    let end = EntryIndex::new(entries.len());
    for (at, entry) in entries.iter().enumerate() {
        match entry {
            Entry::Mark(Mark::PairedBegan(function)) => {
                if let Some((_, pair)) = standing.iter().find(|(address, _)| address == function) {
                    open.push(out.len());
                    out.push(Extent {
                        begins: EntryIndex::new(at),
                        ends: end,
                        pair: *pair,
                        before: None,
                    });
                }
            }
            Entry::Mark(Mark::PairedEnded(_)) => {
                if let Some(call) = open.pop().and_then(|call| out.get_mut(call)) {
                    call.ends = EntryIndex::new(at);
                }
            }
            _ => {}
        }
    }
    for (_, pair) in standing {
        let Some(before) = pair.before.filter(|before| before.run == run) else {
            continue;
        };
        if let Some(call) = out.iter_mut().rfind(|call| call.pair.name == pair.name) {
            call.before = Some(before);
        }
    }
    out
}

#[cfg(test)]
mod tests;
