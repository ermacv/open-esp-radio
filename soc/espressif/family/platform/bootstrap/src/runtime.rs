//! Slice-based stage-two validation, PSRAM probing and relocation.
//! The chip bootstrap checks its physical mapping and flash source, reports
//! progress, publishes the copied code and enters it through [`hand_off`].
//! Every report is a line of the bootstrap's console ([`line`](crate::line)).

use core::mem::size_of;

use oer_portable_machine_mmio::{read_volatile, write_volatile};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_values_checksum::by_word::RecordCrc32ByWord;
use oer_soc_espressif_family_boot::wait::{Boot, BootDeadline};
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_soc_espressif_family_contracts_layout::starts::Refused;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_layout::starts::Stood;
use oer_soc_espressif_family_contracts_layout::{
    Layout,
    stage_two::{CRC_OFFSET, Header as RuntimeHeader},
};

use oer_protocols_host_link_line::text;
#[cfg(any(test, target_arch = "riscv32"))]
use oer_protocols_host_link_line::{EarlyLine, Hex, Octets, early_line};
#[cfg(any(test, target_arch = "riscv32"))]
use oer_protocols_host_link_wire::Table;
use oer_protocols_host_link_wire::Text;

#[cfg(target_arch = "riscv32")]
use crate::line::LastLine;
#[cfg(any(test, target_arch = "riscv32"))]
use crate::line::{BootLog, Line, say};

/// The bootstrap's panic handler: it halts, and the watchdog ends the start. It has no console,
/// which is lent to whatever panicked; the next start tells the stage that this one reached.
/// The bootstrap image invokes it once.
#[macro_export]
macro_rules! panic_handler {
    () => {
        #[panic_handler]
        fn panic(_info: &::core::panic::PanicInfo<'_>) -> ! {
            $crate::halt()
        }
    };
}

/// Begin the bootstrap: any hart but
/// [`oer_soc_espressif_family_contracts_layout::boot::BOOT_HART`] stops here; the
/// boot hart reads the stage the previous boot left in the boot's stage
/// word, then records [`BootStage::Start`] over it. Call it before anything else
/// reads or writes the retained memory, and once the core beside the harts, which
/// may write there, is held (`startup::run`). The console
/// is not installed yet, so the previous stage is returned for
/// [`started`] to print once it is.
#[cfg(target_arch = "riscv32")]
pub fn start(stood: Stood) -> Found {
    let hart = oer_portable_machine_riscv::hart_id();
    if !oer_soc_espressif_family_contracts_layout::boot::may_boot(hart) {
        // Silent: the boot hart may be at the console.
        halt();
    }
    // The previous boot's word is read before this boot's first write.
    let previous = crate::stage_word::previous();
    let start = crate::stage_word::count(previous, stood);
    let refused = crate::stage_word::last_refused();
    crate::stage_word::reached(BootStage::Start);
    Found {
        previous,
        refused,
        start,
        stood,
    }
}

/// What a boot finds and counts before its console is installed.
#[cfg(target_arch = "riscv32")]
#[derive(Clone, Copy)]
pub struct Found {
    previous: crate::stage_word::Previous,
    refused: Option<Refused>,
    start: Option<oer_soc_espressif_family_contracts_layout::starts::Start>,
    stood: Stood,
}

#[cfg(target_arch = "riscv32")]
impl Found {
    pub(crate) fn after_a_program(&self) -> bool {
        self.previous == crate::stage_word::Previous::Reached(BootStage::RuntimeEntered)
    }

    /// The low octet of this start's number, which each of its frames carries.
    pub(crate) const fn octet(&self) -> u8 {
        match self.start {
            Some(start) => start.get().to_le_bytes()[0],
            None => 0,
        }
    }
}

/// Why the start before this one refused: in words where it had these `texts`, else by the
/// numbers in its own, whose image the host may have.
#[cfg(any(test, target_arch = "riscv32"))]
fn refused_before(texts: Table, why: Refused) -> EarlyLine {
    match (Text::new(why.step), Text::new(why.reason)) {
        (Some(step), Some(reason)) if why.table == texts.0 => {
            early_line!(Warn, "it refused at {}: {}", step, reason)
        }
        _ => early_line!(
            Warn,
            "it refused at the text {}, for the text {}, of the table {}",
            why.step,
            why.reason,
            Hex(why.table)
        ),
    }
}

/// Say the stage the previous boot reached last as [`start`] read it and why it refused, if it
/// did, this start's number, and
/// where the boot hart stood if that is known, once the console is installed.
///
/// What the ROM kept of another hart may be of an older start: only the runtime, which knows
/// the last start that released it, tells that.
#[cfg(target_arch = "riscv32")]
pub fn started(console: &mut impl BootLog, found: Found) {
    let number = found.start.map_or(0, |start| start.get());
    say(
        console,
        Line::Start,
        &early_line!(
            Info,
            "start {} is in the bootstrap, the last one reached {}",
            number,
            found.previous.text()
        ),
    );
    if let Some(why) = found.refused {
        let (texts, _) = console.left();
        say(console, Line::Refused, &refused_before(texts, why));
    }
    let [boot, _] = found.stood;
    if boot != 0 {
        say(
            console,
            Line::Stood,
            &early_line!(
                Info,
                "hart 0 stood at {}",
                oer_protocols_host_link_line::Code::At(boot)
            ),
        );
    }
}

/// Record `stage` in the boot's stage word, then say it.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn reached(console: &mut impl BootLog, stage: BootStage, line: Line) {
    crate::stage_word::reached(stage);
    let reached = crate::stage_word::text(stage);
    say(console, line, &early_line!(Info, "reached {}", reached));
}

/// Say `start`, the chip driver's word for whether its owner kept the clock it found or ran its
/// set-up from the reset clock.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn cpu_clock_started(console: &mut impl BootLog, start: Text) {
    say(
        console,
        Line::CpuClock,
        &early_line!(Info, "cpu clock {}", start),
    );
}

/// Say `found`, the chip's word for whether its take kept the console's block or set it up.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn console_taken(console: &mut impl BootLog, found: Text) {
    say(
        console,
        Line::Console,
        &early_line!(Info, "console {}", found),
    );
}

/// Say `start`, the chip driver's word for whether the caches it took loaded ahead by themselves.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn caches_taken(console: &mut impl BootLog, start: Text) {
    say(
        console,
        Line::Caches,
        &early_line!(Info, "cache autoload {}", start),
    );
}

/// Say whether the flash driver's take kept the controllers' set-up and the flash clock it
/// found, or set each up.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn flash_started(
    console: &mut impl BootLog,
    start: oer_soc_espressif_family_boot::flash::FlashStart,
) {
    say(
        console,
        Line::Flash,
        &early_line!(
            Info,
            "flash controllers {}, flash clock {}",
            start.controllers.start(),
            start.clock.start()
        ),
    );
}

/// Say which level the PSRAM is supplied at, and the codes read where the chip carries any.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn psram_supplied(
    console: &mut impl BootLog,
    taken: oer_soc_espressif_family_boot::psram::SupplyTaken,
) {
    let line = match taken.codes() {
        Some(codes) => early_line!(
            Info,
            "psram supply {}: reference {} multiplier {}",
            taken.name(),
            codes.reference,
            codes.multiplier
        ),
        None => early_line!(Info, "psram supply {}", taken.name()),
    };
    say(console, Line::PsramSupply, &line);
}

/// Say the window of the PSRAM's read point that this start found, the point it took, and the
/// temperature sensor's code beside them.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn psram_read_at(
    console: &mut impl BootLog,
    taken: oer_soc_espressif_family_boot::psram::ReadPointTaken,
) {
    say(
        console,
        Line::PsramWindow,
        &early_line!(
            Info,
            "psram reads right from {} to {}, read at {}, temperature code {}",
            taken.window.first,
            taken.window.last,
            taken.chosen,
            taken.sensor.0
        ),
    );
}

/// What a start tells its record of the PSRAM's read point: as it goes on, and as it ends.
#[cfg(any(test, target_arch = "riscv32"))]
pub(crate) fn psram_told(
    found: Result<
        oer_soc_espressif_family_boot::psram::ReadPointTaken,
        oer_soc_espressif_family_boot::BootFailure,
    >,
) -> Option<oer_soc_espressif_family_contracts_layout::starts::PsramRead> {
    use oer_soc_espressif_family_boot::{BootFailure, psram::PsramFailure};
    use oer_soc_espressif_family_contracts_layout::starts::PsramRead;
    match found {
        Ok(taken) => Some(PsramRead::At {
            first: taken.window.first,
            last: taken.window.last,
            chosen: taken.chosen,
            sensor: taken.sensor.0,
        }),
        Err(BootFailure::Psram(PsramFailure::ReadWindow { found, sensor })) => Some(match found {
            Some(window) => PsramRead::TooNarrow {
                first: window.first,
                last: window.last,
                sensor: sensor.0,
            },
            None => PsramRead::Nowhere { sensor: sensor.0 },
        }),
        Err(_) => None,
    }
}

/// Say whose code the bias reference has, the code, and how many calibrations this start made.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn bias_taken(
    console: &mut impl BootLog,
    taken: oer_soc_espressif_family_boot::bias::BiasTaken,
) {
    use oer_soc_espressif_family_boot::bias::BiasTaken;
    let line = match taken {
        BiasTaken::Maker { code } => {
            early_line!(Info, "bias reference by the efuse, code {}", code)
        }
        BiasTaken::Own { code, calibrations } => early_line!(
            Info,
            "bias reference of its own, code {} by {} calibrations",
            code,
            calibrations
        ),
    };
    say(console, Line::BiasReference, &line);
}

/// Say whether the voltage monitor's loop drives the harts' regulator, and the codes and the
/// count at the end of its start, from which the loop moves on.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn voltage_driven(
    console: &mut impl BootLog,
    by: oer_soc_espressif_family_boot::voltage::CoreVoltage,
) {
    use oer_soc_espressif_family_boot::voltage::{CoreVoltage, LoopStarted};
    let line = match by {
        CoreVoltage::Fixed => early_line!(Info, "core voltage fixed"),
        CoreVoltage::Automatic(LoopStarted {
            harts,
            lp_system,
            count,
        }) => early_line!(
            Info,
            "core voltage automatic: harts {} lp-system {} count {}",
            harts,
            lp_system,
            count
        ),
    };
    say(console, Line::CoreVoltage, &line);
}

/// Say the slow clock's rate as measured, and the count it comes from.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn slow_clock_measured(
    console: &mut impl BootLog,
    rate: oer_soc_espressif_family_boot::slow_clock::SlowClockRate,
) {
    say(
        console,
        Line::SlowClock,
        &early_line!(
            Info,
            "rc-slow runs at {} Hz, {} crystal cycles in {} of its own",
            rate.rate().get(),
            rate.crystal_cycles(),
            rate.slow_cycles()
        ),
    );
}

/// Say the flash timing that the sweep applied, and the candidates that passed the direct and
/// the cached reads, a bit each.
#[cfg(any(test, target_arch = "riscv32"))]
pub fn flash_tuned(
    console: &mut impl BootLog,
    timing: oer_soc_espressif_family_boot::flash::FlashTiming,
) {
    say(
        console,
        Line::FlashTiming,
        &early_line!(
            Info,
            "flash timing {}, direct reads {} cached reads {}",
            timing.index,
            Hex(timing.direct_mask.into()),
            Hex(timing.cache_mask.into())
        ),
    );
}

/// The entry word of the packed runtime `payload`, for [`hand_off`]'s
/// constant. A payload too short to hold a header only type-checks (an empty
/// stand-in): its entry is 0, which no header names, and [`stage`] rejects it.
pub const fn runtime_entry(payload: &[u8]) -> usize {
    match oer_soc_espressif_family_contracts_layout::stage_two::entry_of(payload) {
        Some(entry) => entry as usize,
        None => 0,
    }
}

/// The used-hart mask of the packed runtime `payload` (one bit per hart),
/// for the bootstrap's constant: it opens the instruction bus of each used
/// secondary. A payload too short to hold a header (an empty stand-in) uses
/// none, and [`stage`] rejects it.
pub const fn runtime_harts(payload: &[u8]) -> u32 {
    match oer_soc_espressif_family_contracts_layout::stage_two::harts_of(payload) {
        Some(harts) => harts,
        None => 0,
    }
}

/// The octets that [`stage`] zeroes behind the packed runtime `payload`, for the chip's count of
/// what a start takes. A payload too short to hold a header has none, and is rejected there.
pub const fn runtime_zeroed(payload: &[u8]) -> usize {
    match oer_soc_espressif_family_contracts_layout::stage_two::zeroed_of(payload) {
        Some(zeroed) => zeroed as usize,
        None => 0,
    }
}

/// A completed step, reported before the next staging operation begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StageProgress {
    Psram,
    DestinationCrc,
}

/// A rejected PSRAM region or stage-two image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StageError {
    PsramRegion,
    PsramProbe,
    ShortHeader,
    Header,
    PayloadLength,
    /// The copy's checksum is wrong, and so is the flash's own, read again for it.
    SourceCrc {
        expected: u32,
        observed: u32,
    },
    /// The copy's checksum is wrong, and the flash reads right the second time: the copy is at
    /// fault, or one read of the flash was.
    DestinationCrc {
        expected: u32,
        observed: u32,
    },
    /// The boot's deadline passed between two blocks of a stretch.
    Deadline(oer_soc_espressif_family_boot::wait::WaitFailure),
}

impl StageError {
    pub fn reason(self) -> Text {
        match self {
            Self::PsramRegion => text!("psram-init"),
            Self::PsramProbe => text!("psram-probe"),
            Self::ShortHeader => text!("short-header"),
            Self::Header => text!("header"),
            Self::PayloadLength => text!("payload-length"),
            Self::SourceCrc { .. } => text!("source-crc"),
            Self::DestinationCrc { .. } => text!("destination-crc"),
            Self::Deadline(failure) => failure.reason(),
        }
    }
}

/// A checked image, retaining its exclusive payload loan until handoff. It
/// is entered only once [published](Self::publish).
#[derive(Debug)]
#[must_use = "the checked image must be published before handoff"]
pub struct Staged<'a> {
    payload: &'a mut [u8],
    entry: usize,
}

impl<'a> Staged<'a> {
    pub fn entry(&self) -> usize {
        self.entry
    }

    /// The actual address of the copied bytes.
    pub fn load_address(&self) -> usize {
        self.payload.as_ptr() as usize
    }

    pub fn payload_len(&self) -> usize {
        self.payload.len()
    }

    /// Publish the image to instruction fetch by `publish`, the chip's
    /// publication, called once with the address of the copied bytes and
    /// their number.
    ///
    /// # Errors
    ///
    /// The publication's failure: the image is gone, and nothing is left to
    /// enter.
    pub fn publish<E>(
        self,
        publish: impl FnOnce(usize, usize) -> Result<(), E>,
    ) -> Result<Published<'a>, E> {
        publish(self.load_address(), self.payload_len())?;
        Ok(Published(self))
    }
}

/// An image published to instruction fetch, the only one [`hand_off`]
/// enters: [`Staged::publish`] alone makes it.
#[derive(Debug)]
#[must_use = "the published image is what the handoff enters"]
pub struct Published<'a>(Staged<'a>);

impl<'a> Published<'a> {
    /// The image as it was staged.
    pub const fn image(&self) -> &Staged<'a> {
        &self.0
    }
}

/// Probe `psram`, validate and copy `payload`, zero its BSS and check the copy, by the one
/// checksum on the way to an image: it finds a wrong flash and a wrong copy alike. Only where it is
/// wrong the flash is read once more, to tell the two apart.
/// Header addresses are offsets within `layout.psram`; `psram` lends that
/// complete region. The chip bootstrap checks the slice's physical base and
/// the source's flash mapping before staging proceeds past the probe.
///
/// Writes stay ordered: two volatile u32 probe words, payload copy, BSS zero,
/// then volatile destination CRC reads. `report` observes each completed step.
///
/// # Errors
///
/// Returns a typed region, header, length or checksum failure. A refused
/// header or length leaves payload and BSS untouched; behind a wrong checksum both are
/// written, and there is no image to enter.
///
/// The payload loan prevents rewriting the region before publication:
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_family_platform_bootstrap::stage;
/// use oer_soc_espressif_family_contracts_layout::Layout;
/// fn rewrite(
///     layout: &Layout,
///     payload: &[u8],
///     psram: &mut [u8],
///     deadline: &oer_soc_espressif_family_boot::wait::BootDeadline<'_, impl oer_portable_time_contracts_clock::Clock<oer_soc_espressif_family_boot::wait::Boot>>,
/// ) {
///     let staged = stage(layout, payload, psram, deadline, |_| {}).expect("valid image");
///     psram.fill(0);
///     let _ = staged.payload_len();
/// }
/// ```
pub fn stage<'a>(
    layout: &Layout,
    payload: &[u8],
    psram: &'a mut [u8],
    deadline: &BootDeadline<'_, impl Clock<Boot>>,
    report: impl FnMut(StageProgress),
) -> Result<Staged<'a>, StageError> {
    stage_in_blocks::<PAYLOAD_BLOCK>(layout, payload, psram, deadline, copy_block, report)
}

/// The bytes the payload's copy, its BSS's zeroing and each checksum handle
/// between two checks of the boot's deadline: past the deadline at most one
/// block runs.
const PAYLOAD_BLOCK: usize = 4096;

/// Copy one block. Zip copies the complete range without a panicking slice-copy entry point,
/// as one copy, by words where both lie on them.
fn copy_block(block: &mut [u8], source: &[u8]) {
    for (byte, &source) in block.iter_mut().zip(source) {
        *byte = source;
    }
}

/// [`stage`] in blocks of `BLOCK` bytes, each stretch checking the boot's
/// deadline before every block, each block copied by `copy`.
fn stage_in_blocks<'a, const BLOCK: usize>(
    layout: &Layout,
    payload: &[u8],
    psram: &'a mut [u8],
    deadline: &BootDeadline<'_, impl Clock<Boot>>,
    copy: impl Fn(&mut [u8], &[u8]),
    mut report: impl FnMut(StageProgress),
) -> Result<Staged<'a>, StageError> {
    const {
        if BLOCK == 0 {
            panic!("a block holds a byte");
        }
    };
    let check = |stretch| deadline.check(stretch).map_err(StageError::Deadline);
    if psram.len() != layout.psram.length() as usize {
        return Err(StageError::PsramRegion);
    }
    verify_psram_probe(psram)?;
    report(StageProgress::Psram);

    let header = RuntimeHeader::from_le_bytes(payload).ok_or(StageError::ShortHeader)?;
    let validated = validate_header(header, layout)?;
    if validated.payload_len != payload.len() {
        return Err(StageError::PayloadLength);
    }

    let destination = psram
        .get_mut(validated.payload.clone())
        .ok_or(StageError::Header)?;
    // The validated range and payload have the same checked length.
    for (block, source) in blocks_mut::<BLOCK>(destination).zip(blocks::<BLOCK>(payload)) {
        check("payload-copy")?;
        copy(block, source);
    }
    let bss = psram.get_mut(validated.bss).ok_or(StageError::Header)?;
    for block in blocks_mut::<BLOCK>(bss) {
        check("payload-bss")?;
        block.fill(0);
    }
    let destination = psram.get_mut(validated.payload).ok_or(StageError::Header)?;
    let destination_crc = payload_crc32::<BLOCK>(destination, || check("payload-destination-crc"))?;
    let expected = header.payload_crc32;
    if destination_crc != expected {
        // An image has many times the octets of the cache, so this reads the flash and not what
        // the copy read.
        let source_crc = payload_crc32::<BLOCK>(payload, || check("payload-source-crc"))?;
        return Err(if source_crc == expected {
            StageError::DestinationCrc {
                expected,
                observed: destination_crc,
            }
        } else {
            StageError::SourceCrc {
                expected,
                observed: source_crc,
            }
        });
    }
    report(StageProgress::DestinationCrc);
    Ok(Staged {
        payload: destination,
        entry: header.entry as usize,
    })
}

/// Say that the program is entered, leave it what it goes on from, run the final boot writes and enter the
/// published stage two with interrupts disabled. Never returns.
///
/// `finish_boot` feeds the RTC watchdog immediately before the jump and leaves it armed;
/// all fallible boot work must already have completed.
///
/// `ENTRY` is the stage-two entry the bootstrap's build knows (the entry word
/// of the payload it carries, see [`runtime_entry`]). The jump goes to
/// that constant, so the stack analysis sees where the bootstrap's stack
/// ends; the header's own entry must equal it or the bootstrap halts with an
/// error instead of jumping.
///
/// # Safety
///
/// The bytes of `published` are a stage-two image linked for this chip and
/// for the address it lies at, and `ENTRY` is its reset entry, which installs
/// its own stack. The publication that made `published` has put these bytes
/// before instruction fetch. The caller runs on hart 0 with interrupts
/// disabled, and nothing of it is used after the jump but what the handoff
/// contract gives the image.
#[cfg(target_arch = "riscv32")]
#[expect(unsafe_code, reason = "enters the stage-two image")]
pub(crate) unsafe fn hand_off<C: BootLog, const ENTRY: usize>(
    console: &mut C,
    published: Published<'_>,
    finish_boot: impl FnOnce(),
) -> ! {
    let staged = published.image();
    let payload_end = staged.load_address().checked_add(staged.payload_len());
    if staged.entry != ENTRY
        || !payload_end.is_some_and(|end| (staged.load_address()..end).contains(&ENTRY))
    {
        fail(console, text!("hand-off"), text!("entry-mismatch"));
    }
    crate::stage_word::reached(BootStage::Handoff);
    say(
        console,
        Line::Handoff,
        &early_line!(Info, "enters the program"),
    );
    // Behind the bootstrap's last line: the program goes on in the same sequence.
    let (texts, before) = console.left();
    crate::stage_word::said(texts, before);
    finish_boot();
    // SAFETY: the entry equals the build's constant and lies in the checked
    // executable range of the published image, which this function's caller
    // promises is this chip's; its entry installs its own stack.
    unsafe { oer_portable_machine_riscv::jump_to_entry::<ENTRY>() }
}

struct ValidatedLayout {
    payload: core::ops::Range<usize>,
    payload_len: usize,
    bss: core::ops::Range<usize>,
}

fn validate_header(header: RuntimeHeader, layout: &Layout) -> Result<ValidatedLayout, StageError> {
    let load_address = header.load_address;
    let Some(header_end) = load_address.checked_add(size_of::<RuntimeHeader>() as u32) else {
        return Err(StageError::Header);
    };
    if !header.is_compatible()
        || load_address != layout.runtime_psram.origin()
        || header.payload_end <= load_address
        || header.text_start < header_end
        || header.text_end <= header.text_start
        || header.text_end > header.payload_end
        || header.entry < header.text_start
        || header.entry >= header.text_end
        || !header.entry.is_multiple_of(2)
        || header.bss_start < header.payload_end
        || header.bss_end < header.bss_start
        || header.payload_end > layout.psram.end()
        || header.bss_end > layout.psram.end()
        || !uses_valid_harts(header.harts, layout)
    {
        return Err(StageError::Header);
    }
    let offset = |address: u32| {
        address
            .checked_sub(layout.psram.origin())
            .map(|offset| offset as usize)
            .ok_or(StageError::Header)
    };
    Ok(ValidatedLayout {
        payload: offset(load_address)?..offset(header.payload_end)?,
        payload_len: (header.payload_end - load_address) as usize,
        bss: offset(header.bss_start)?..offset(header.bss_end)?,
    })
}

/// The image uses the boot hart and no hart outside the layout's geometry.
fn uses_valid_harts(harts: u32, layout: &Layout) -> bool {
    let boot = 1_u32
        .checked_shl(layout.boot_hart)
        .is_some_and(|bit| harts & bit != 0);
    let outside = 1_u32
        .checked_shl(layout.harts)
        .map_or(0, |bit| harts & !bit.wrapping_sub(1));
    boot && outside == 0
}

fn verify_psram_probe(psram: &mut [u8]) -> Result<(), StageError> {
    let probe = psram.get_mut(0x100..0x108).ok_or(StageError::PsramRegion)?;
    let words: &mut [u32] =
        bytemuck::try_cast_slice_mut(probe).map_err(|_| StageError::PsramRegion)?;
    for (word, expected) in words.iter_mut().zip([0x31a5_c33c, 0xc35a_3cc3]) {
        write_volatile(word, expected);
        if read_volatile(word) != expected {
            return Err(StageError::PsramProbe);
        }
    }
    Ok(())
}

/// `octets` in blocks of `BLOCK`, what is left over last.
fn blocks<const BLOCK: usize>(octets: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut left = octets;
    core::iter::from_fn(move || {
        let (block, rest) = left.split_at_checked(left.len().min(BLOCK))?;
        left = rest;
        (!block.is_empty()).then_some(block)
    })
}

/// [`blocks`] to write.
fn blocks_mut<const BLOCK: usize>(octets: &mut [u8]) -> impl Iterator<Item = &mut [u8]> {
    let mut left = octets;
    core::iter::from_fn(move || {
        let octets = core::mem::take(&mut left);
        let (block, rest) = octets.split_at_mut_checked(octets.len().min(BLOCK))?;
        left = rest;
        (!block.is_empty()).then_some(block)
    })
}

/// The payload's checksum, each octet read from memory: by words where they lie on them.
fn payload_crc32<const BLOCK: usize>(
    payload: &[u8],
    mut check: impl FnMut() -> Result<(), StageError>,
) -> Result<u32, StageError> {
    let mut crc = RecordCrc32ByWord::with_field_at(CRC_OFFSET);
    for block in blocks::<BLOCK>(payload) {
        check()?;
        let (before, words, after) = bytemuck::pod_align_to::<u8, u32>(block);
        before.iter().for_each(|byte| crc.push(read_volatile(byte)));
        for word in words {
            crc.push_word(read_volatile(word).to_le_bytes());
        }
        after.iter().for_each(|byte| crc.push(read_volatile(byte)));
    }
    Ok(crc.finish())
}

/// The one way out of a start that failed: say `line`, again and again, until the watchdog ends
/// the start. Nobody feeds it here.
#[cfg(target_arch = "riscv32")]
fn end(console: &mut impl BootLog, step: Text, reason: Text, line: &EarlyLine) -> ! {
    let (texts, _) = console.left();
    crate::stage_word::refuse(texts, step, reason);
    while console.last(line) == LastLine::Again {}
    halt()
}

/// Say the typed cold-boot failure, retaining its observed density, and halt.
#[cfg(target_arch = "riscv32")]
pub fn fail_boot(
    console: &mut impl BootLog,
    step: Text,
    error: oer_soc_espressif_family_boot::BootFailure,
) -> ! {
    end(console, step, error.reason(), &refused(error))
}

/// The octets of a wait's name, which its bound has beside it and no text of the ELF.
#[cfg(any(test, target_arch = "riscv32"))]
const WAIT: usize = 32;

#[cfg(any(test, target_arch = "riscv32"))]
fn refused(error: oer_soc_espressif_family_boot::BootFailure) -> EarlyLine {
    use oer_soc_espressif_family_boot::{BootFailure, psram::PsramFailure};

    let reason = error.reason();
    match error {
        BootFailure::Wait(failure) => waited(reason, failure),
        BootFailure::Psram(PsramFailure::DensityMismatch { found }) => {
            early_line!(Error, "the bootstrap failed, {}: found {}", reason, found)
        }
        BootFailure::Psram(PsramFailure::UnsupportedDensity(code)) => {
            early_line!(Error, "the bootstrap failed, {}: code {}", reason, code)
        }
        BootFailure::Psram(PsramFailure::ReadWindow {
            found: Some(window),
            sensor,
        }) => early_line!(
            Error,
            "the bootstrap failed, {}: reads right from {} to {}, temperature code {}",
            reason,
            window.first,
            window.last,
            sensor.0
        ),
        BootFailure::Psram(PsramFailure::ReadWindow {
            found: None,
            sensor,
        }) => early_line!(
            Error,
            "the bootstrap failed, {}: reads right nowhere, temperature code {}",
            reason,
            sensor.0
        ),
        BootFailure::Pma(failure) => early_line!(
            Error,
            "the bootstrap failed, {}: index {} written {} read {}",
            reason,
            Hex(failure.index),
            Hex(failure.written),
            Hex(failure.read)
        ),
        _ => failed(reason),
    }
}

#[cfg(any(test, target_arch = "riscv32"))]
fn failed(reason: Text) -> EarlyLine {
    early_line!(Error, "the bootstrap failed, {}", reason)
}

#[cfg(any(test, target_arch = "riscv32"))]
fn waited(reason: Text, failure: oer_soc_espressif_family_boot::wait::WaitFailure) -> EarlyLine {
    early_line!(
        Error,
        "the bootstrap failed, {}: the wait {}",
        reason,
        Octets::<WAIT>::of(failure.wait().as_bytes())
    )
}

/// Say a typed staging failure and halt the bootstrap.
#[cfg(target_arch = "riscv32")]
pub fn fail_stage(console: &mut impl BootLog, error: StageError) -> ! {
    end(
        console,
        text!("staging"),
        error.reason(),
        &stage_failure(error),
    )
}

#[cfg(any(test, target_arch = "riscv32"))]
fn stage_failure(error: StageError) -> EarlyLine {
    let reason = error.reason();
    match error {
        StageError::SourceCrc { expected, observed } => early_line!(
            Error,
            "the bootstrap failed, {}: expected {} observed {}",
            reason,
            Hex(expected),
            Hex(observed)
        ),
        StageError::DestinationCrc { expected, observed } => early_line!(
            Error,
            "the bootstrap failed, {}: expected {} observed {}, and the flash reads right the second time: the copy is wrong, or one read was",
            reason,
            Hex(expected),
            Hex(observed)
        ),
        StageError::Deadline(failure) => waited(reason, failure),
        _ => failed(reason),
    }
}

/// Say `reason`, for which `step` refused, and halt.
#[cfg(target_arch = "riscv32")]
pub fn fail(console: &mut impl BootLog, step: Text, reason: Text) -> ! {
    end(console, step, reason, &failed(reason))
}

/// Wait for the watchdog.
#[cfg(target_arch = "riscv32")]
pub fn halt() -> ! {
    loop {
        oer_portable_machine_riscv::wait_for_interrupt();
    }
}

#[cfg(test)]
mod tests;
