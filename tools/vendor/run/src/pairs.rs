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
//! The whole-run comparison reads a parting that lies wholly inside the
//! vendor's procedure of a pair as held by that pair ([`held`]).

use oer_analysis_journal_run::{
    image::Image,
    planes::{self, Asked, Mark, Planed, Time},
    report, run,
};
use oer_analysis_riscv_execute::{Contents, Memory, Reg, Segment};
use oer_portable_machine_model::{Access, AsWritten, Entry, EntryIndex, JournalLog};
use oer_portable_values_address_space::{Address, Image as Space};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::Command;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::OnTheBus;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;

use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use crate::ours::Counting;

pub mod ampdu_delimiters;
pub mod bt_tx_pwctrl;
pub mod he_ampdu_length;
pub mod mac_quiet;
pub mod mac_stop;
pub mod open_i2c;
mod rates;
pub mod tsens;
pub mod tsens_init;
pub mod txdc_pwdet;

/// The models a pair's sides run over.
pub type Devices = PhyDevices<AsWritten>;

/// One step of a side: a command of the analog bus, another access, what
/// the code asks of time there, or, after them, an octet it left in a
/// structure of memory the hardware reads or what it answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Command(Command),
    Access(Access),
    Time(Time),
    /// The octet left in the field `of` a structure.
    Left {
        of: &'static str,
        octet: u8,
    },
    /// What the function answered: the vendor's `a0` at its return.
    Answer(u32),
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
                Time::Timer(asked) => format!("timer {} µs", asked.as_micros()),
                Time::Wait { word, bound, ended } => format!(
                    "wait {}+{:#05x}, bound {:?}, {ended:?}",
                    word.region.name(),
                    word.offset,
                    bound.map(Asked::as_micros)
                ),
                Time::Unplaced(mark) => format!("mark {}", report::shown(mark)),
            },
            Self::Left { of, octet } => format!("left {of} = {octet}"),
            Self::Answer(value) => format!("answer {value}"),
        }
    }
}

/// `entries` as steps: the journal's view (its accesses, its time) with
/// each write of a host's control word read as its command
/// ([`bus_view`]), and the reads of those words (the busy polls) left out.
pub fn steps(entries: &[Entry<Mark>]) -> Vec<Step> {
    let bus = bus_view(entries);
    let commands: std::collections::BTreeMap<EntryIndex, Command> = bus
        .iter()
        .filter_map(|(at, entry)| match entry {
            Entry::Mark(OnTheBus::Command(command)) => Some((*at, *command)),
            _ => None,
        })
        .collect();
    let kept: std::collections::BTreeSet<EntryIndex> = bus
        .iter()
        .filter_map(|(at, entry)| matches!(entry, Entry::Access(_)).then_some(*at))
        .collect();
    planes::view(entries)
        .into_iter()
        .filter_map(|viewed| match viewed.entry {
            Planed::Access(access) => match commands.get(&viewed.at) {
                Some(command) => Some(Step::Command(*command)),
                None => kept.contains(&viewed.at).then_some(Step::Access(access)),
            },
            Planed::Time(time) => Some(Step::Time(time)),
        })
        .collect()
}

/// Whether ours's `steps` are `expected`, step by step ([`Step::same`]).
pub fn holds(ours: &[Step], expected: &[Step]) -> bool {
    ours.len() == expected.len() && ours.iter().zip(expected).all(|(one, two)| one.same(two))
}

/// How the vendor's side starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Start {
    /// A function of the ROM's, in the library-linked image: the library's
    /// installer of its leaves into the ROM's function table
    /// ([`INSTALLER`]) run first, and the ROM's PHY state pointer
    /// ([`STATE_POINTER`]) on a zeroed block of the pair's
    /// ([`with_state_block`]).
    RomInLibrary,
    /// A function of the library, in the same image, started the same way.
    InLibrary,
    /// A function of the MAC library, in an image of its own: the pinned
    /// `libpp.a` over the ROM. Nothing runs before it.
    Mac,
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

/// The ROM's pointer to its PHY state (`phy_param_rom`, `.bss`): zero until
/// the library's init points it at `phy_param`.
pub const STATE_POINTER: &str = "phy_param_rom";

/// Where a pair puts the block the pointer names, outside every segment of
/// the image, and its length.
const STATE_BLOCK: Address<Space> = Address::new(0xfffd_0000);
const STATE_BYTES: usize = 64;

/// `image` with its pointer `name`, a word of its data, at `to`.
///
/// # Errors
///
/// The image names no such pointer in its data, or its memory cannot be
/// placed again.
fn pointed(mut image: Image, name: &str, to: Address<Space>) -> Result<Image, String> {
    let pointer = image
        .object(name)
        .ok_or_else(|| format!("the image has no `{name}`"))?;
    let mut written = false;
    let segments: Vec<Segment> = image
        .memory
        .segments()
        .iter()
        .map(|segment| {
            let at = pointer
                .checked_sub(segment.base())
                .and_then(|offset| usize::try_from(offset.get()).ok());
            match (segment.contents(), at) {
                (Contents::Data(bytes), Some(offset)) => {
                    let mut bytes = bytes.clone();
                    if let Some(word) = bytes.get_mut(offset..offset.saturating_add(4)) {
                        word.copy_from_slice(&to.get().to_le_bytes());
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

/// `image` with `phy_param_rom` pointing at a zeroed block of the pair's:
/// what the ROM's procedure reads through it, it has written first (each
/// pair says which fields, with its `SOURCE:`).
///
/// # Errors
///
/// The image names no `phy_param_rom`, or the block cannot be placed.
pub fn with_state_block(image: Image) -> Result<Image, String> {
    let mut image = pointed(image, STATE_POINTER, STATE_BLOCK)?;
    image
        .give(Segment::new(
            STATE_BLOCK,
            Contents::Data(vec![0; STATE_BYTES]),
        ))
        .map_err(|error| format!("{error:?}"))?;
    Ok(image)
}

/// Our side of a pair: our procedure for a case over the journal's
/// memories, and what it made ([`Made`]) or its failure, in words.
pub type RunOurs<C> = for<'c> fn(
    C,
    &Counting<'c, Devices>,
    &'c JournalLog<Devices, Mark>,
    RadioMemories,
) -> Result<Made, String>;

/// What our side made of a case.
pub struct Made {
    /// The count of the journal's entries when the procedure returned.
    pub entries: usize,
    /// What it left in the memory the pair compares, as steps; none for a
    /// pair of accesses alone.
    pub left: Vec<Step>,
}

impl Made {
    /// The entries of `log` and nothing left in memory.
    pub fn accesses(log: &JournalLog<Devices, Mark>) -> Self {
        Self {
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

/// What of a function's answer a pair compares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answers {
    /// Nothing: its steps are what it does.
    Left,
    /// Its `a0`, as [`Step::Answer`]: a function of its arguments and of
    /// memory. Ours gives its own among [`Made::left`].
    Compared,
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
    /// The vendor's function's arguments for a case, in its registers.
    pub arguments: fn(C) -> Vec<(Reg, u32)>,
    /// The structures of memory the vendor's function works over; `None`
    /// for a pair of accesses alone.
    pub structures: Option<Structures<C>>,
    /// Each pointer of the vendor's data the function reads through, with
    /// the object the vendor's own start leaves it at, both by symbol; the
    /// `SOURCE:` is the pair's module's.
    pub pointers: &'static [(&'static str, &'static str)],
    /// Whether what the function answers is compared, after its other steps.
    pub answers: Answers,
    pub cases: &'static [C],
    /// What each word reads, on both sides, until a side writes it and where
    /// no model answers it.
    pub fill: u32,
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
    /// symbol, each with the value it gives in `a0`: a procedure between a
    /// pair's edges that is not the pair's subject. Ours leaves the same
    /// out: its side is the edges alone.
    pub answered: &'static [(&'static str, u32)],
    /// Each stated difference's name; its reason and `SOURCE:` are the
    /// expectation's, in the pair's module.
    pub differences: &'static [&'static str],
    /// What ours is expected to do where the vendor did `vendor`.
    pub expected: fn(C, &[Step]) -> Vec<Step>,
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

impl<C: Copy> Pair<C> {
    /// Run `case`: ours, then the vendor's from `image` (already started as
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
        case: C,
    ) -> Result<Ran, String> {
        let mut ours_log = JournalLog::marked((self.models)(case));
        let memories = RadioMemories::new(&mut ours_log, self.fill);
        let ended = {
            let log = &ours_log;
            let counter = Counting::new(log);
            (self.run_ours)(case, &counter, log, memories)
        };
        let entries = ours_log.entries();
        let ours = match &ended {
            Ok(Made {
                entries: made,
                left,
            }) => {
                let mut ours = steps(entries.get(..*made).unwrap_or(&entries));
                ours.extend_from_slice(left);
                ours
            }
            Err(_) => steps(&entries),
        };
        let ours_end = ended.map(|_| ());
        let mut vendor_log = JournalLog::marked((self.models)(case));
        let _placed: RadioMemories = RadioMemories::new(&mut vendor_log, self.fill);
        let mut answered = Vec::with_capacity(self.answered.len());
        for (name, value) in self.answered {
            let at = image
                .function(name)
                .ok_or_else(|| format!("the image has no `{name}`, which the pair answers"))?;
            answered.push((at, *value));
        }
        let mut image = image.clone();
        for (pointer, object) in self.pointers {
            let to = image
                .object(object)
                .ok_or_else(|| format!("the image has no `{object}`"))?;
            image = pointed(image, pointer, to)?;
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
            span: None,
            paired: &[],
            overridden: &[],
            weak: image.weak(),
        };
        let (ran, begins, left) = match installer {
            Some(installer) => {
                let (installed, read) = run::run_after(
                    &image,
                    (installer, &[]),
                    &[],
                    (entry, |_: &Memory| (self.arguments)(case)),
                    calls,
                    &vendor_log,
                    &mut |_, _| {},
                );
                match read {
                    Some(read) => (read.run, read.begins, Some(read.left)),
                    None => (installed, 0, None),
                }
            }
            None => (
                run::run(
                    &image,
                    entry,
                    &(self.arguments)(case),
                    calls,
                    &vendor_log,
                    &mut |_, _| {},
                ),
                0,
                None,
            ),
        };
        let mut vendor = steps(vendor_log.entries().get(begins..).unwrap_or_default());
        if let (Some(structures), Some(left)) = (&self.structures, &left) {
            vendor.extend((structures.left)(left));
        }
        if self.answers == Answers::Compared {
            vendor.extend(ran.answer.map(Step::Answer));
        }
        let expected = (self.expected)(case, &vendor);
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
    /// `phy_tsens_read_init` against the sensor's power-on for a
    /// registration.
    TsensReadInit,
    /// `phy_txdc_cal_pwdet_init` against our TX DC through the power
    /// detector inside its fields' level.
    TxdcPwdet,
    /// `phy_bt_tx_pwctrl_init` against our Bluetooth TX power's level.
    BtTxPwctrl,
    /// `ppProcTxSecFrame`'s count of an HT subframe's empty delimiters
    /// against our device's.
    AmpduDelimiters,
    /// `rx11AXRate2AMPDULimit`'s longest HE aggregate of a rate against the
    /// longest ours makes.
    HeAmpduLength,
    /// `hal_mac_deinit`, the MAC asked to stop around a move of the channel,
    /// against our quiet.
    MacQuiet,
    /// `hal_deinit`, the words the vendor's stop takes back in the MAC's
    /// block, against what our stop writes of them.
    MacStop,
}

impl Paired {
    /// Every pair.
    pub const ALL: [Self; 9] = [
        Self::TsensTempRead,
        Self::OpenI2cXpd,
        Self::TsensReadInit,
        Self::TxdcPwdet,
        Self::BtTxPwctrl,
        Self::AmpduDelimiters,
        Self::HeAmpduLength,
        Self::MacQuiet,
        Self::MacStop,
    ];

    /// The pair's name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::TsensTempRead => tsens::PAIR.name,
            Self::OpenI2cXpd => open_i2c::PAIR.name,
            Self::TsensReadInit => tsens_init::PAIR.name,
            Self::TxdcPwdet => txdc_pwdet::PAIR.name,
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.name,
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.name,
            Self::HeAmpduLength => he_ampdu_length::PAIR.name,
            Self::MacQuiet => mac_quiet::PAIR.name,
            Self::MacStop => mac_stop::PAIR.name,
        }
    }

    /// The vendor's function the pair holds.
    pub const fn vendor(self) -> &'static str {
        match self {
            Self::TsensTempRead => tsens::PAIR.vendor,
            Self::OpenI2cXpd => open_i2c::PAIR.vendor,
            Self::TsensReadInit => tsens_init::PAIR.vendor,
            Self::TxdcPwdet => txdc_pwdet::PAIR.vendor,
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.vendor,
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.vendor,
            Self::HeAmpduLength => he_ampdu_length::PAIR.vendor,
            Self::MacQuiet => mac_quiet::PAIR.vendor,
            Self::MacStop => mac_stop::PAIR.vendor,
        }
    }

    /// The stated differences, counted.
    pub const fn differences(self) -> usize {
        match self {
            Self::TsensTempRead => tsens::PAIR.differences.len(),
            Self::OpenI2cXpd => open_i2c::PAIR.differences.len(),
            Self::TsensReadInit => tsens_init::PAIR.differences.len(),
            Self::TxdcPwdet => txdc_pwdet::PAIR.differences.len(),
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.differences.len(),
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.differences.len(),
            Self::HeAmpduLength => he_ampdu_length::PAIR.differences.len(),
            Self::MacQuiet => mac_quiet::PAIR.differences.len(),
            Self::MacStop => mac_stop::PAIR.differences.len(),
        }
    }

    /// How the vendor's side of the pair starts.
    pub const fn start(self) -> Start {
        match self {
            Self::TsensTempRead => tsens::PAIR.start,
            Self::OpenI2cXpd => open_i2c::PAIR.start,
            Self::TsensReadInit => tsens_init::PAIR.start,
            Self::TxdcPwdet => txdc_pwdet::PAIR.start,
            Self::BtTxPwctrl => bt_tx_pwctrl::PAIR.start,
            Self::AmpduDelimiters => ampdu_delimiters::PAIR.start,
            Self::HeAmpduLength => he_ampdu_length::PAIR.start,
            Self::MacQuiet => mac_quiet::PAIR.start,
            Self::MacStop => mac_stop::PAIR.start,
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
            Self::TsensReadInit => report(&tsens_init::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::TxdcPwdet => report(&txdc_pwdet::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::BtTxPwctrl => report(&bt_tx_pwctrl::PAIR, image, functions, hold, |case| {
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
            Self::MacQuiet => report(&mac_quiet::PAIR, image, functions, hold, |case| {
                format!("{case:?}")
            }),
            Self::MacStop => report(&mac_stop::PAIR, image, functions, hold, |case| {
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
    let mut parted = 0_usize;
    let mut weak = std::collections::BTreeSet::new();
    for case in pair.cases {
        let mut ran = pair.run(image, functions, hold, *case)?;
        weak.append(&mut ran.weak);
        let outcome = ran.outcome();
        if outcome != Outcome::Holds {
            parted = parted.saturating_add(1);
        }
        out.push_str(&format!(
            "  case {}: {} (ours {:?}, vendor {:?}, {} steps)\n",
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
        pair.cases.len().saturating_sub(parted),
        pair.cases.len()
    ));
    out.push_str(&crate::report::weak(&weak, &|at| {
        image.function_at(at).map(|function| function.name.as_str())
    }));
    Ok((out, parted, pair.cases.len()))
}

/// The first address of each pair's vendor function in `image`: the calls
/// the whole run marks ([`run::Calls::paired`]).
pub fn addresses(image: &Image) -> Vec<Address<Space>> {
    Paired::ALL
        .iter()
        .filter_map(|pair| image.function(pair.vendor()))
        .collect()
}

/// One call of a pair's vendor function in a record: the entries of its
/// call's mark and its return's, and the call's target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extent {
    pub begins: EntryIndex,
    pub ends: EntryIndex,
    pub function: Address<Space>,
}

impl Extent {
    /// Whether the record's entry `at` lies inside the call.
    pub const fn holds(&self, at: EntryIndex) -> bool {
        at.get() > self.begins.get() && at.get() < self.ends.get()
    }
}

/// Each call of a pair's vendor function `entries` marks: from its
/// [`Mark::PairedBegan`] to its [`Mark::PairedEnded`]. A call whose return
/// the record does not hold runs to the record's end.
pub fn extents(entries: &[Entry<Mark>]) -> Vec<Extent> {
    let mut out = Vec::new();
    let mut open: Option<(EntryIndex, Address<Space>)> = None;
    for (at, entry) in entries.iter().enumerate() {
        match entry {
            Entry::Mark(Mark::PairedBegan(function)) => {
                open = Some((EntryIndex::new(at), *function));
            }
            Entry::Mark(Mark::PairedEnded(_)) => {
                if let Some((begins, function)) = open.take() {
                    out.push(Extent {
                        begins,
                        ends: EntryIndex::new(at),
                        function,
                    });
                }
            }
            _ => {}
        }
    }
    if let Some((begins, function)) = open {
        out.push(Extent {
            begins,
            ends: EntryIndex::new(entries.len()),
            function,
        });
    }
    out
}

/// The one rule of the whole run: a parting whose vendor side lies wholly
/// inside one call of a pair's vendor function is held by that pair. The
/// vendor's side is `inside`, the record entries of its accesses in the
/// block; where it has none (ours alone parts there), `around`, the
/// entries of the vendor's accesses just before and just after the block,
/// both inside the call. The call of `extents` that holds them, if one.
pub fn held(
    extents: &[Extent],
    inside: &[EntryIndex],
    around: (Option<EntryIndex>, Option<EntryIndex>),
) -> Option<Extent> {
    let entries: Vec<EntryIndex> = if inside.is_empty() {
        match around {
            (Some(before), Some(after)) => vec![before, after],
            _ => return None,
        }
    } else {
        inside.to_vec()
    };
    extents
        .iter()
        .find(|extent| entries.iter().all(|&at| extent.holds(at)))
        .copied()
}

#[cfg(test)]
mod tests;
