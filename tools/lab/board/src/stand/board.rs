//! One board of the stand as the host reaches it: its stand-file reference,
//! where it was last seen, its chip, its reset ladder and its hub power,
//! and every operation on it (a write, a start, a reset, a console, its
//! power). Only the LAB service, the one owner of the stand's hardware,
//! runs them.
//!
//! A [`Board`] needs only the stand file and the host: its hub port's
//! power, its console without a reset and where it is. Every operation that
//! depends on its chip (a write, an RTS, JTAG or download reset, a console
//! opened by a reset, the reset ladder, the proof of power loss) belongs to
//! a [`ProfiledBoard`], which only a chip with a profile yields.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use oer_tools_os_durable::FileSystem;

use oer_board_device::image::{Receipt, Store, Transport};
use oer_board_identity::DeviceId;
use oer_tools_chip_facts::Start;
use oer_tools_lab_model::{BoardRef, ResetStep, Stand};
use oer_tools_vendor_boot_chain::second_stage::{self, SecondStage};

use oer_board_device::console;
use oer_board_device::openocd::Openocd;
use oer_board_device::port::{Port, retrying};
use oer_board_device::reset;
use oer_tools_lab_model::rom::{RecoveryStep, ResetPath, Rung};

use crate::power::{BoardPower, HubPower, PowerCycle, PowerLoss, ResetCauseField};

/// How often, how long and how far apart the reset cause is read after a
/// power cycle.
const RESET_CAUSE_ATTEMPTS: u32 = 5;
const RESET_CAUSE_READ: std::time::Duration = std::time::Duration::from_secs(20);
const RESET_CAUSE_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// How long a reset's console is read for the ROM's line.
const BANNER: Duration = Duration::from_secs(2);
/// How long a board's port may take to return after a reset.
const REATTACH: Duration = Duration::from_secs(10);
/// How long a returned port may take until the stand's user may open it.
const PORT_ACCESS: Duration = Duration::from_secs(3);

/// A board of the stand file: what it is, where it was last seen, its reset
/// ladder and its hub power; the operations that need no chip profile, whose
/// programs (`uhubctl`, OpenOCD) start under `parent`.
#[derive(Clone, Debug)]
pub struct Board {
    parent: oer_tools_os_process::Parent,
    /// Where the board's last port and its hub's sysfs are looked for. A
    /// port that returns is waited for on the host's serial ports, and
    /// OpenOCD is located in the host's ESP-IDF tools.
    fs: oer_board_device::host::Files,
    pub reference: BoardRef,
    /// Where the board was last seen; a reset or power cycle can move it.
    port: PathBuf,
    reset: Vec<ResetStep>,
    power: BoardPower,
}

/// What [`ProfiledBoard::examine`] read of a board that stopped answering.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoardExamination {
    /// Each hart, read or with why it was not.
    pub harts: Vec<oer_board_device::openocd::HartView>,
    /// The code of the reset cause, when the profile names its field and
    /// the word was read.
    pub reset_cause: Option<u32>,
    /// The boot's stage word, when the chip has one and it was read.
    pub boot_stage: Option<BootStageRead>,
}

/// The boot's stage word as read by the board's JTAG: the raw word and the
/// stage it records, none when it records no stage
/// (`oer_soc_espressif_family_platform_layout::boot_stage`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BootStageRead {
    pub word: u32,
    pub stage: Option<oer_soc_espressif_family_platform_layout::boot_stage::BootStage>,
}

/// A board whose chip has a profile: the operations of its [`Board`] and
/// those that depend on its chip.
#[derive(Clone, Debug)]
pub struct ProfiledBoard {
    board: Board,
    /// The chip as espflash names it.
    espflash_chip: String,
    /// Where the chip holds why it last reset, which a power cycle reads.
    reset_cause: Option<ResetCauseField>,
    /// The address of the boot's stage word, from the chip's facts.
    boot_stage_word: Option<u32>,
}

impl std::ops::Deref for ProfiledBoard {
    type Target = Board;

    fn deref(&self) -> &Board {
        &self.board
    }
}

impl Board {
    /// `board` of `stand`, last seen at `port` of `fs`, with what powers it:
    /// the hub port when its reset ladder includes `power`, or why that port
    /// is not known, which each operation that asks for its power answers.
    /// No chip profile is read; [`Self::profiled`] reads it.
    pub fn new(
        parent: oer_tools_os_process::Parent,
        fs: Arc<dyn FileSystem>,
        stand: &Stand,
        board: &oer_tools_lab_model::Board,
        port: PathBuf,
    ) -> crate::stand::Result<Self> {
        let power = crate::power::hub_port(parent, fs.as_ref(), stand, board);
        Self::with_power(parent, fs, board, port, power)
    }

    fn with_power(
        parent: oer_tools_os_process::Parent,
        fs: Arc<dyn FileSystem>,
        board: &oer_tools_lab_model::Board,
        port: PathBuf,
        power: BoardPower,
    ) -> crate::stand::Result<Self> {
        Ok(Self {
            parent,
            fs: oer_board_device::host::Files(fs),
            reference: board.reference()?,
            port,
            reset: board.reset.clone(),
            power,
        })
    }

    /// The attached board of `stand` that `query` names (an id, a chip with
    /// one board, or a MAC), at its `/dev/serial/by-id` port.
    pub fn attached(
        parent: oer_tools_os_process::Parent,
        stand: &Stand,
        query: &str,
    ) -> crate::stand::Result<Self> {
        let board = stand.resolve(query)?;
        let mac = board.device_id()?;
        let port = oer_board_device::discovery::port_of(&mac)?
            .ok_or_else(|| format!("the board {mac} is not attached"))?;
        Self::new(
            parent,
            Arc::new(oer_tools_os_durable::Host),
            stand,
            board,
            port,
        )
    }

    /// The board with its chip's profile from the repository at `root`;
    /// refused for a chip without one, naming what still works.
    pub fn profiled(self, root: &Path) -> crate::stand::Result<ProfiledBoard> {
        let profile = oer_tools_chip_profile::Profile::load(
            &oer_tools_os_durable::Host,
            root,
            &self.reference.chip,
        );
        let mut inputs = oer_tools_os_durable::inputs::Inputs::default();
        let stage = oer_tools_vendor_boot_chain::second_stage::read(
            &mut oer_tools_chip_profile::Tree {
                fs: &oer_tools_os_durable::Host,
                root,
                inputs: &mut inputs,
            },
            &self.reference.chip,
        );
        let reset_cause = match &profile {
            Ok(profile) => profile
                .facts
                .reset_cause
                .as_ref()
                .map(|field| ResetCauseField::resolve(root, &profile.facts.id, field))
                .transpose()?,
            Err(_) => None,
        };
        self.with_profile(profile, stage, reset_cause)
    }

    /// The board with `profile`, the profile of its chip as it was loaded,
    /// whose reset cause is `reset_cause`; refused for a chip without one,
    /// naming what still works.
    fn with_profile(
        self,
        profile: oer_tools_chip_profile::Result<oer_tools_chip_profile::Profile>,
        stage: oer_tools_vendor_boot_chain::Result<SecondStage>,
        reset_cause: Option<ResetCauseField>,
    ) -> crate::stand::Result<ProfiledBoard> {
        let profile = profile.map_err(|error| {
            format!(
                "board `{}`: {error}; without a chip profile only its hub port's power, \
                 its console without a reset and its description work",
                self.reference.id
            )
        })?;
        let stage = stage.map_err(|error| format!("board `{}`: {error}", self.reference.id))?;
        // The boot's stage word lies in the chip's retained memory, below
        // the reserve of the second stage that boots it.
        let boot_stage_word = match (&profile.facts.memory, &stage.memory) {
            (Some(memory), Some(_)) if memory.retained.is_some() => Some(
                second_stage::boot_stage_word(memory, &stage)
                    .map_err(|error| format!("board `{}`: {error}", self.reference.id))?,
            ),
            _ => None,
        };
        Ok(ProfiledBoard {
            board: self,
            boot_stage_word,
            espflash_chip: profile.facts.espflash_chip,
            reset_cause,
        })
    }

    pub fn mac(&self) -> &DeviceId {
        &self.reference.mac
    }

    pub fn chip(&self) -> &str {
        &self.reference.chip
    }

    /// Where the board was last seen.
    pub fn port(&self) -> &Path {
        &self.port
    }

    /// Whether the board resets by its hub port's power and that port is
    /// known.
    pub fn has_power(&self) -> bool {
        matches!(self.power, BoardPower::Port(_))
    }
}

/// A board's open console: it reads and writes the port
/// ([`std::io::Read`], [`std::io::Write`]), or becomes its lines
/// ([`BoardConsole::lines`]).
#[derive(Debug)]
pub struct BoardConsole {
    port: Port,
}

impl std::io::Read for BoardConsole {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        std::io::Read::read(&mut self.port, buffer)
    }
}

impl std::io::Write for BoardConsole {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut self.port, bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.port)
    }
}

impl BoardConsole {
    /// Reset the chip behind this console into its image over its USB
    /// Serial/JTAG, the console's input drained just before the reset edge.
    /// A failure may come after the edge: the image may have started.
    pub fn reset_into_image(&mut self) -> std::io::Result<()> {
        reset::reset_usb_serial_jtag(&mut self.port)
    }

    /// The open port.
    pub fn into_port(self) -> Port {
        self.port
    }

    /// The lines the console receives.
    pub fn lines(self) -> BoardLines {
        BoardLines {
            lines: console::lines(self.port),
        }
    }
}

/// A board's console lines.
pub struct BoardLines {
    lines: console::Lines,
}

impl std::ops::Deref for BoardLines {
    type Target = console::Lines;

    fn deref(&self) -> &console::Lines {
        &self.lines
    }
}

impl Board {
    /// The board's port now: where it was while that exists in the board's
    /// file system, else its port once it is attached again within `within`,
    /// enumerated on the host; absent when it did not return. A port or an
    /// enumeration that could not be read is the error.
    pub fn current_port(&self, within: Duration) -> crate::stand::Result<Option<PathBuf>> {
        if oer_board_device::host::required(&self.port, self.fs.0.kind(&self.port))?.is_some() {
            return Ok(Some(self.port.clone()));
        }
        oer_board_device::discovery::wait_for(self.mac(), within)
    }

    /// The receipt of `bundle` when the board runs it, by the devices
    /// layer's receipts in `store` (never by the stand's journal), read
    /// once: the basis of a skipped flash.
    pub fn carries(
        &self,
        store: &Store,
        bundle: &oer_tools_image_bundle::ImageBundle,
    ) -> crate::stand::Result<Option<Receipt>> {
        oer_board_device::image::carries(store, self.mac(), bundle)
    }

    /// The board's console read for `watch` without resetting it, once its
    /// port is back; a port that did not return or could not be opened is
    /// the error, never an empty console.
    pub fn console(&self, watch: Duration) -> crate::stand::Result<String> {
        let port = self
            .current_port(REATTACH)?
            .ok_or("the board's port did not return")?;
        let serial = reset::open_without_reset(&port)?;
        Ok(console::read_for(serial, watch))
    }

    /// The ROM's reset line after a reset whose own read gave `banner`. A
    /// chip whose USB Serial/JTAG port re-enumerates prints its banner
    /// before the port returns: where `banner` holds no line, the console
    /// is read again once the port is back, and a console that could not
    /// be read then is a fault that names the reset as done.
    fn line_after(&self, banner: Option<&str>) -> crate::stand::Result<Option<String>> {
        if let Some(line) = banner.and_then(oer_board_identity::rom::reset_line) {
            return Ok(Some(line));
        }
        let console = self.console(BANNER).map_err(|error| {
            format!(
                "the board was reset, but its console could not be read for the ROM's line: {error}"
            )
        })?;
        Ok(oer_board_identity::rom::reset_line(&console))
    }

    /// Open the board's console without a reset, retrying while the port is
    /// still held by the reader of a previous reset or returning after one.
    pub fn open_console(&self) -> crate::stand::Result<BoardConsole> {
        let port = self
            .current_port(REATTACH)?
            .ok_or("the board's port is gone")?;
        let port = retrying(PORT_ACCESS, || reset::open_without_reset(&port))?;
        Ok(BoardConsole { port })
    }

    fn require_power(&self) -> crate::stand::Result<&HubPower> {
        match &self.power {
            BoardPower::Port(power) => Ok(power),
            BoardPower::NotInLadder => Err(
                "the board does not reset by power; add `power` to its `reset` in the stand file"
                    .into(),
            ),
            BoardPower::Unknown(why) => Err(format!(
                "the board resets by power, but the hub port that powers it is unknown: {why}; {}",
                why.fix()
            )
            .into()),
        }
    }

    /// Power the board off and on, watching it leave USB and return.
    pub fn power_cycle_observed(&self) -> crate::stand::Result<PowerCycle> {
        self.require_power()?
            .cycle_observed(self.parent, self.mac())
    }

    /// Power the board off and on and wait until its port is back and open
    /// to the stand's user: a power-on reset into the image in its flash.
    pub fn power_on(&self) -> crate::stand::Result<()> {
        self.power_cycle_observed()?.verdict()?;
        let port = self
            .current_port(REATTACH)?
            .ok_or("the board's port did not return after its power")?;
        // udev hands the returned port to the stand's group a moment after
        // it appears.
        retrying(PORT_ACCESS, || reset::open_without_reset(&port))
            .map(drop)
            .map_err(|_| format!("{} stayed closed after its power", port.display()).into())
    }

    /// Cycle the power of the board's hub port: the one reset that needs no
    /// chip profile. A power-on reset re-enumerates the port, so the ROM's
    /// reset line is read from the console once the port is back.
    pub fn power_reset(&self) -> crate::stand::Result<Option<String>> {
        Power(self).reset()?;
        self.line_after(None)
    }
}

impl ProfiledBoard {
    /// Write `bundle`, known as `image`, into the board's flash over USB by
    /// the one write operation (`oer_board_device::image`, which publishes the receipt
    /// into `store`), start it as the bundle's start policy says and confirm
    /// the start; `by` is the run or command that writes. A board
    /// that is not on USB, because its image switched its USB Serial/JTAG
    /// off, is put into its ROM's download mode first through its hub
    /// port's power.
    pub fn flash(
        &self,
        store: &Store,
        bundle: &oer_tools_image_bundle::ImageBundle,
        image: &str,
        by: &str,
    ) -> crate::stand::Result<Receipt> {
        let reference = &self.reference;
        if bundle.chip != reference.chip {
            return Err(format!(
                "board `{}` is an {}; the bundle is an {} image",
                reference.id, reference.chip, bundle.chip
            )
            .into());
        }
        let port = self.flashable_port()?;
        let written = oer_board_device::image::write(
            store,
            self.mac(),
            bundle,
            image,
            Transport {
                port: &port,
                espflash_chip: &self.espflash_chip,
                hold: false,
            },
            by,
        )?;
        self.start(written.pending_start())?;
        written.started()
    }

    /// Write `bundle`, known as `image`, over USB like [`Self::flash`], but
    /// leave the chip in its ROM loader: the caller starts it, by the
    /// console's own reset ([`Self::open_console_from_reset`]), and confirms
    /// the start ([`oer_board_device::image::Written::started`]).
    pub fn write_held<'a>(
        &'a self,
        store: &'a Store,
        bundle: &oer_tools_image_bundle::ImageBundle,
        image: &str,
        by: &str,
    ) -> crate::stand::Result<oer_board_device::image::Written<'a>> {
        let reference = &self.reference;
        if bundle.chip != reference.chip {
            return Err(format!(
                "board `{}` is an {}; the bundle is an {} image",
                reference.id, reference.chip, bundle.chip
            )
            .into());
        }
        let port = self.flashable_port()?;
        let written = oer_board_device::image::write(
            store,
            self.mac(),
            bundle,
            image,
            Transport {
                port: &port,
                espflash_chip: &self.espflash_chip,
                hold: true,
            },
            by,
        )?;
        Ok(written)
    }

    /// Start the image a write left as `start` needs: nothing after the
    /// writer's own reset, else a power-on reset where the board resets by
    /// power and an RTS reset where its reset ladder has no `power`. A
    /// board whose ladder lists `power` on a port that is not known is
    /// refused: its image stays written and not started.
    fn start(&self, start: Start) -> crate::stand::Result<()> {
        match (start, &self.power) {
            (Start::Reset, _) => Ok(()),
            (Start::PowerOn, BoardPower::Port(_)) => self.power_on(),
            (Start::PowerOn, BoardPower::NotInLadder) => {
                let port = self
                    .current_port(REATTACH)?
                    .ok_or("the board's port is gone")?;
                drop(reset::reset_into_application(&port)?);
                Ok(())
            }
            (Start::PowerOn, BoardPower::Unknown(why)) => Err(format!(
                "board `{}`: the image is written and not started: it starts by power, but the \
                 hub port that powers it is unknown: {why}; {}",
                self.reference.id,
                why.fix()
            )
            .into()),
        }
    }

    /// The port a write goes through: the board's port, or, when the board
    /// is not on USB, its port after a download entry.
    fn flashable_port(&self) -> crate::stand::Result<PathBuf> {
        // A port that could not be read refuses here: the board is not
        // power-cycled into its download mode on it.
        if let Some(port) = self.current_port(Duration::ZERO)? {
            return Ok(port);
        }
        if matches!(self.power, BoardPower::NotInLadder) {
            return Err(format!(
                "board `{}` is not on USB and does not reset by power; a person must reset it",
                self.reference.id
            )
            .into());
        }
        let banner = self.download_entry()?;
        eprintln!(
            "hil: board `{}` was not on USB; its ROM now waits for the flash: {}",
            self.reference.id,
            oer_board_identity::rom::reset_line(&banner)
                .as_deref()
                .unwrap_or("no reset line")
        );
        self.current_port(REATTACH)?
            .ok_or_else(|| "the board's port did not return after its download entry".into())
    }

    /// The rungs of the board's reset ladder, in the stand file's order. A
    /// `power` rung whose hub port is not known stays, and its reset fails
    /// with the cause.
    pub fn rungs(&self) -> Vec<Box<dyn Rung + '_>> {
        self.reset.iter().map(|step| self.rung(*step)).collect()
    }

    /// The rung of `step`.
    fn rung(&self, step: ResetStep) -> Box<dyn Rung + '_> {
        match step {
            ResetStep::UsbJtagRts => Box::new(Rts(self)),
            ResetStep::Jtag => Box::new(Jtag(self)),
            ResetStep::Power => Box::new(Power(self)),
        }
    }

    /// Reset the board through `path` and return the ROM's reset line it
    /// printed: the rung of that kind, whether or not the board's ladder
    /// lists it.
    pub fn reset(&self, path: ResetPath) -> crate::stand::Result<Option<String>> {
        let banner = match path {
            ResetPath::Rts => Rts(self).reset()?,
            ResetPath::Jtag => Jtag(self).reset()?,
            ResetPath::Power => return self.power_reset(),
            ResetPath::Download => Some(self.download_entry()?),
        };
        self.line_after(banner.as_deref())
    }

    /// Reset the board into its image through the first reset its stand
    /// file lists, its one rung: the ROM's reset line it printed, or its
    /// failure ([`RestartFailed`]). A ladder without a reset is refused
    /// before any act; a rung that fails says in its own error whether it
    /// touched the board. No later rung is tried on a failure.
    pub fn restart(&self) -> crate::stand::Result<Option<String>> {
        let step = *self.reset.first().ok_or(RestartFailed::NoReset)?;
        let banner = first_rung(step, &*self.rung(step))?;
        self.line_after(banner.as_deref())
    }

    /// Reset the board into its flashed application over RTS and return
    /// its console, open from the reset on, so no line of the boot is
    /// missed.
    pub fn reset_into_console(&self) -> crate::stand::Result<BoardConsole> {
        let port = self
            .current_port(REATTACH)?
            .ok_or("the board's port is gone")?;
        let port = retrying(PORT_ACCESS, || reset::reset_into_application(&port))?;
        Ok(BoardConsole { port })
    }

    /// Open the board's console and reset it into its image over its USB
    /// Serial/JTAG, which discards what the port held before.
    pub fn open_console_from_reset(&self) -> crate::stand::Result<BoardConsole> {
        let mut console = self.open_console()?;
        console.reset_into_image()?;
        Ok(console)
    }

    /// Examine the board by its JTAG without a reset and without a power
    /// cycle: each hart's registers ([`oer_board_device::openocd::EXAMINED`]) or why it
    /// could not be read, and the word of its reset cause, decoded, when
    /// its profile names one. The chip runs on after it. For a board that
    /// stopped answering, before anything resets it.
    pub fn examine(&self) -> crate::stand::Result<BoardExamination> {
        let openocd = Openocd::locate(self.parent)?;
        let words = self
            .reset_cause
            .as_ref()
            .map(|field| field.address)
            .into_iter()
            .chain(self.boot_stage_word)
            .collect::<Vec<_>>();
        let examination =
            openocd.examine(self.chip(), self.mac().as_ref(), &words, RESET_CAUSE_READ)?;
        let reset_cause = self.reset_cause.as_ref().and_then(|field| {
            examination
                .words
                .iter()
                .find(|(address, _)| *address == field.address)
                .and_then(|(_, word)| word.map(|word| field.cause(word).code))
        });
        let boot_stage = self
            .boot_stage_word
            .and_then(|address| boot_stage_at(&examination.words, address));
        Ok(BoardExamination {
            harts: examination.harts,
            reset_cause,
            boot_stage,
        })
    }

    /// Power the board off and on, watching it leave USB and return, then
    /// read through its JTAG why it last reset: a power-on reset proves that
    /// its port cuts its power. The read halts the core for a moment and
    /// lets it run on; the image in flash must leave the chip's JTAG on and
    /// not reset again, as the verification of a port arranges.
    pub fn prove_power_loss(&self) -> crate::stand::Result<PowerLoss> {
        let field = self.reset_cause.as_ref().ok_or_else(|| {
            format!(
                "the {} profile names no reset cause, so a power cycle cannot be proven",
                self.chip()
            )
        })?;
        self.require_power()?
            .prove_power_loss(self.parent, self.mac(), || {
                let openocd = Openocd::locate(self.parent)?;
                let mut last = None;
                // The USB-JTAG answers a moment after the board's USB returns.
                for _ in 0..RESET_CAUSE_ATTEMPTS {
                    match openocd.read_word(
                        self.chip(),
                        self.mac().as_ref(),
                        field.address,
                        RESET_CAUSE_READ,
                    ) {
                        Ok(word) => return Ok(field.cause(word)),
                        Err(error) => last = Some(error),
                    }
                    oer_tools_os_process::sleep(RESET_CAUSE_RETRY)?;
                }
                Err(last.unwrap_or_else(|| "no attempt was made".into()))
            })
    }

    /// Power the board off and on and, as soon as its USB returns, reset it
    /// into its ROM's download mode through the USB Serial/JTAG; the console
    /// the ROM printed. Only a board that resets by power has it.
    pub fn download_entry(&self) -> crate::stand::Result<String> {
        self.power_cycle_observed()?.verdict()?;
        let port = self
            .current_port(REATTACH)?
            .ok_or("the board's port did not return after its power")?;
        // udev hands the returned port to the stand's group a moment after
        // it appears: retry the open briefly, then reset at once.
        let serial = retrying(PORT_ACCESS, || reset::reset_into_download(&port))?;
        Ok(console::read_for(serial, BANNER))
    }
}

/// Why [`ProfiledBoard::restart`] gave no reset through the board's first
/// rung. No later rung was tried.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestartFailed {
    /// The board's ladder lists no reset: the one refusal, before any act.
    NoReset,
    /// The ladder's first rung, `step`, failed with `why`, the rung's own
    /// error, which says whether the board was touched: a refusal before
    /// the rung acted, or a fault after it (a port switched off, a reset
    /// under way, an open retried after the reset).
    FirstRung { step: ResetStep, why: String },
}

impl RestartFailed {
    /// What the stand's owner does next.
    pub fn fix(&self) -> &'static str {
        match self {
            Self::NoReset => "list the board's resets in its `reset` in the stand file",
            Self::FirstRung { .. } => {
                "its error says whether the board was touched; mend what that reset needs, or put \
                 first in the board's `reset` in the stand file a reset this host can take; \
                 `cargo stand board reset --via` takes any one of them"
            }
        }
    }
}

impl std::fmt::Display for RestartFailed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoReset => write!(formatter, "the board's stand file lists no reset"),
            Self::FirstRung { step, why } => write!(
                formatter,
                "the board's first reset, `{}`, failed: {why}; no other reset was tried",
                step.as_str()
            ),
        }?;
        write!(formatter, "; {}", self.fix())
    }
}

impl std::error::Error for RestartFailed {}

/// Take `rung`, the first of the ladder, of `step`: its read console, or its
/// error, as it came, inside the failure that names the rung.
fn first_rung(step: ResetStep, rung: &dyn Rung) -> Result<Option<String>, RestartFailed> {
    rung.reset().map_err(|error| RestartFailed::FirstRung {
        step,
        why: error.to_string(),
    })
}

struct Rts<'a>(&'a Board);

impl Rung for Rts<'_> {
    fn step(&self) -> RecoveryStep {
        RecoveryStep::RtsReset
    }

    fn reset(&self) -> crate::stand::Result<Option<String>> {
        let port = self
            .0
            .current_port(Duration::from_secs(5))?
            .ok_or("the board's port is gone")?;
        let serial = retrying(PORT_ACCESS, || reset::reset_into_application(&port))?;
        Ok(Some(console::read_for(serial, BANNER)))
    }
}

struct Jtag<'a>(&'a Board);

impl Rung for Jtag<'_> {
    fn step(&self) -> RecoveryStep {
        RecoveryStep::JtagReset
    }

    /// The console is opened first, without touching the reset lines, so
    /// the read starts before the reset's banner. A board off USB has no
    /// console to read and is reset all the same; a console that is there
    /// and cannot be opened refuses the reset.
    fn reset(&self) -> crate::stand::Result<Option<String>> {
        let openocd = Openocd::locate(self.0.parent)?;
        let serial = match self.0.current_port(Duration::ZERO)? {
            Some(port) => Some(reset::open_without_reset(&port).map_err(|error| {
                format!(
                    "the board's console could not be opened before its JTAG reset: {error}; the \
                     board was not reset"
                )
            })?),
            None => None,
        };
        openocd.reset(self.0.chip(), self.0.mac())?;
        Ok(serial.map(|serial| console::read_for(serial, BANNER)))
    }
}

struct Power<'a>(&'a Board);

impl Rung for Power<'_> {
    fn step(&self) -> RecoveryStep {
        RecoveryStep::PowerCycle
    }

    fn reset(&self) -> crate::stand::Result<Option<String>> {
        self.0.require_power()?.cycle(self.0.parent)?;
        Ok(None)
    }
}

/// The boot's stage word among the `words` an examination read, found at
/// its own `address`: its value and the stage it records, or none when the
/// word was not read.
fn boot_stage_at(words: &[(u32, Option<u32>)], address: u32) -> Option<BootStageRead> {
    words
        .iter()
        .find(|(read, _)| *read == address)
        .and_then(|(_, word)| *word)
        .map(|word| BootStageRead {
            word,
            stage: oer_soc_espressif_family_platform_layout::boot_stage::BootStage::read(word),
        })
}

#[cfg(test)]
mod tests;
