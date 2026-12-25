//! Slice-based stage-two validation, PSRAM probing and relocation.
//! The chip bootstrap checks its physical mapping and flash source, reports
//! progress, publishes the copied code and enters it through [`hand_off`].
//! Every report goes through the early writer `C` the bootstrap names
//! ([`EarlyText`](oer_soc_espressif_family_contracts_platform::EarlyText)), which also
//! prints its panic ([`panic_handler!`]).

use core::mem::size_of;

use oer_portable_machine_mmio::{read_volatile, write_volatile};
use oer_portable_time_contracts_clock::Clock;
use oer_portable_values_checksum::RecordCrc32;
use oer_soc_espressif_family_boot::wait::{Boot, BootDeadline};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_layout::boot_stage::BootStage;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_layout::starts::Stood;
use oer_soc_espressif_family_contracts_layout::{
    Layout,
    stage_two::{CRC_OFFSET, Header as RuntimeHeader},
};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_platform::EarlyText;

#[cfg(target_arch = "riscv32")]
use crate::line::{Line, record, say};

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
    crate::stage_word::reached(BootStage::Start);
    Found {
        previous,
        start,
        stood,
    }
}

/// What a boot finds and counts before its console is installed.
#[cfg(target_arch = "riscv32")]
#[derive(Clone, Copy)]
pub struct Found {
    previous: crate::stage_word::Previous,
    start: Option<oer_soc_espressif_family_contracts_layout::starts::Start>,
    stood: Stood,
}

/// Print `OER_BOOT bootstrap=START previous=<stage> start=<number>`, the stage the previous
/// boot reached last as [`start`] read it, and where the boot hart stood if that is known, once
/// the console is installed.
///
/// What the ROM kept of another hart may be of an older start: only the runtime, which knows
/// the last start that released it, tells that.
#[cfg(target_arch = "riscv32")]
pub fn started(console: &mut impl EarlyText, found: Found) {
    say(console, Line::Start, |text| {
        text.push(b"OER_BOOT bootstrap=START previous=");
        text.push(found.previous.name().as_bytes());
        text.push(b" start=");
        decimal(
            found.start.map_or(0, |start| start.get() as usize),
            &mut |digits| text.push(digits),
        );
        text.push(b"\r\n");
    });
    let [boot, _] = found.stood;
    if boot != 0 {
        say(console, Line::Stood, |text| {
            StoodRecord(boot).write(|octets| text.push(octets));
        });
    }
}

/// `OER_BOOT stood hart0=0x<pc>`: where the boot hart stood when it was reset.
#[cfg(any(test, target_arch = "riscv32"))]
struct StoodRecord(u32);

#[cfg(any(test, target_arch = "riscv32"))]
impl StoodRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        output(b"OER_BOOT stood hart0=0x");
        let [high1, high0, low1, low0] = self.0.to_be_bytes();
        hex_u16(u16::from_be_bytes([high1, high0]), &mut output);
        hex_u16(u16::from_be_bytes([low1, low0]), &mut output);
        output(b"\r\n");
    }
}

/// Record `stage` in the boot's stage word, then print its `OER_BOOT` line.
#[cfg(target_arch = "riscv32")]
pub fn reached(console: &mut impl EarlyText, stage: BootStage, line: Line) {
    crate::stage_word::reached(stage);
    named(console, line, "OER_BOOT bootstrap=", stage.name());
}

/// Print `line`: what it says, and the word for it.
#[cfg(target_arch = "riscv32")]
fn named(console: &mut impl EarlyText, line: Line, says: &'static str, word: &'static str) {
    say(console, line, |text| {
        text.push(says.as_bytes());
        text.push(word.as_bytes());
        text.push(b"\r\n");
    });
}

/// Print the CPU clock's `OER_BOOT` line: `start`, the chip driver's word
/// for whether its owner kept the clock it found or ran its set-up from
/// the reset clock.
#[cfg(target_arch = "riscv32")]
pub fn cpu_clock_started(console: &mut impl EarlyText, start: &'static str) {
    named(console, Line::CpuClock, "OER_BOOT cpu-clock=", start);
}

/// Print the console's `OER_BOOT` line: `found`, the chip's word for whether its take kept the
/// block or set it up.
#[cfg(target_arch = "riscv32")]
pub fn console_taken(console: &mut impl EarlyText, found: &'static str) {
    named(console, Line::Console, "OER_BOOT console=", found);
}

/// Print the caches' `OER_BOOT` line: `start`, the chip driver's word for
/// whether the caches it took loaded ahead by themselves.
#[cfg(target_arch = "riscv32")]
pub fn caches_taken(console: &mut impl EarlyText, start: &'static str) {
    named(console, Line::Caches, "OER_BOOT cache-autoload=", start);
}

/// Print the flash driver's `OER_BOOT` line: whether its take kept the
/// controllers' set-up and the flash clock it found, or set each up.
#[cfg(target_arch = "riscv32")]
pub fn flash_started(
    console: &mut impl EarlyText,
    start: oer_soc_espressif_family_boot::flash::FlashStart,
) {
    say(console, Line::Flash, |text| {
        text.push(b"OER_BOOT flash-start=");
        text.push(start.controllers.start().as_bytes());
        text.push(b" flash-clock=");
        text.push(start.clock.start().as_bytes());
        text.push(b"\r\n");
    });
}

/// Print the PSRAM supply's `OER_BOOT` line: which level was taken, and the codes read where
/// the chip carries any.
#[cfg(target_arch = "riscv32")]
pub fn psram_supplied(
    console: &mut impl EarlyText,
    taken: oer_soc_espressif_family_boot::psram::SupplyTaken,
) {
    say(console, Line::PsramSupply, |text| {
        SupplyRecord(taken).write(|octets| text.push(octets));
    });
}

#[cfg(any(test, target_arch = "riscv32"))]
struct SupplyRecord(oer_soc_espressif_family_boot::psram::SupplyTaken);

#[cfg(any(test, target_arch = "riscv32"))]
impl SupplyRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        output(b"OER_BOOT psram-supply=");
        output(self.0.name().as_bytes());
        if let Some(codes) = self.0.codes() {
            output(b" reference=");
            decimal(usize::from(codes.reference), &mut output);
            output(b" multiplier=");
            decimal(usize::from(codes.multiplier), &mut output);
        }
        output(b"\r\n");
    }
}

/// Print the PSRAM's read point's `OER_BOOT` line: the window that this start found, the point
/// it took, and the temperature sensor's code beside them.
#[cfg(target_arch = "riscv32")]
pub fn psram_read_at(
    console: &mut impl EarlyText,
    taken: oer_soc_espressif_family_boot::psram::ReadPointTaken,
) {
    say(console, Line::PsramWindow, |text| {
        ReadPointRecord(taken).write(|octets| text.push(octets));
    });
}

#[cfg(any(test, target_arch = "riscv32"))]
struct ReadPointRecord(oer_soc_espressif_family_boot::psram::ReadPointTaken);

#[cfg(any(test, target_arch = "riscv32"))]
impl ReadPointRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        let oer_soc_espressif_family_boot::psram::ReadPointTaken {
            window,
            chosen,
            sensor,
        } = self.0;
        output(b"OER_BOOT psram-window");
        for (name, value) in [
            (&b" first="[..], window.first),
            (b" last=", window.last),
            (b" chosen=", chosen),
            (b" tsens=", sensor.0),
        ] {
            output(name);
            decimal(usize::from(value), &mut output);
        }
        output(b"\r\n");
    }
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

/// Print the bias reference's `OER_BOOT` line: whose code it has, the code, and how many
/// calibrations this start made.
#[cfg(target_arch = "riscv32")]
pub fn bias_taken(
    console: &mut impl EarlyText,
    taken: oer_soc_espressif_family_boot::bias::BiasTaken,
) {
    say(console, Line::BiasReference, |text| {
        BiasRecord(taken).write(|octets| text.push(octets));
    });
}

#[cfg(any(test, target_arch = "riscv32"))]
struct BiasRecord(oer_soc_espressif_family_boot::bias::BiasTaken);

#[cfg(any(test, target_arch = "riscv32"))]
impl BiasRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        use oer_soc_espressif_family_boot::bias::BiasTaken;
        output(b"OER_BOOT bias-reference=");
        match self.0 {
            BiasTaken::Maker { code } => {
                output(b"efuse code=");
                decimal(usize::from(code), &mut output);
            }
            BiasTaken::Own { code, calibrations } => {
                output(b"own code=");
                decimal(usize::from(code), &mut output);
                output(b" calibrations=");
                decimal(usize::from(calibrations), &mut output);
            }
        }
        output(b"\r\n");
    }
}

/// Print the harts' regulator's `OER_BOOT` line: whether the voltage monitor's loop drives
/// it, and the codes and the count at the end of its start, from which the loop moves on.
#[cfg(target_arch = "riscv32")]
pub fn voltage_driven(
    console: &mut impl EarlyText,
    by: oer_soc_espressif_family_boot::voltage::CoreVoltage,
) {
    say(console, Line::CoreVoltage, |text| {
        VoltageRecord(by).write(|octets| text.push(octets));
    });
}

#[cfg(any(test, target_arch = "riscv32"))]
struct VoltageRecord(oer_soc_espressif_family_boot::voltage::CoreVoltage);

#[cfg(any(test, target_arch = "riscv32"))]
impl VoltageRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        use oer_soc_espressif_family_boot::voltage::{CoreVoltage, LoopStarted};
        output(b"OER_BOOT core-voltage=");
        match self.0 {
            CoreVoltage::Fixed => output(b"fixed"),
            CoreVoltage::Automatic(LoopStarted {
                harts,
                lp_system,
                count,
            }) => {
                output(b"automatic harts=");
                decimal(usize::from(harts), &mut output);
                output(b" lp-system=");
                decimal(usize::from(lp_system), &mut output);
                output(b" count=");
                decimal(usize::from(count), &mut output);
            }
        }
        output(b"\r\n");
    }
}

/// Print the measured slow clock's `OER_BOOT` line: its rate, and the
/// count it comes from.
#[cfg(target_arch = "riscv32")]
pub fn slow_clock_measured(
    console: &mut impl EarlyText,
    rate: oer_soc_espressif_family_boot::slow_clock::SlowClockRate,
) {
    say(console, Line::SlowClock, |text| {
        SlowClockRecord(rate).write(|octets| text.push(octets));
    });
}

/// Print the flash tuning's `OER_BOOT` line: the applied candidate and the
/// candidates that passed the direct and the cached reads.
#[cfg(target_arch = "riscv32")]
pub fn flash_tuned(
    console: &mut impl EarlyText,
    timing: oer_soc_espressif_family_boot::flash::FlashTiming,
) {
    say(console, Line::FlashTiming, |text| {
        FlashTimingRecord(timing).write(|octets| text.push(octets));
    });
}

#[cfg(any(test, target_arch = "riscv32"))]
struct FlashTimingRecord(oer_soc_espressif_family_boot::flash::FlashTiming);

#[cfg(any(test, target_arch = "riscv32"))]
impl FlashTimingRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        output(b"OER_BOOT flash-timing index=");
        decimal(usize::from(self.0.index), &mut output);
        output(b" direct=0x");
        hex_u16(self.0.direct_mask, &mut output);
        output(b" cache=0x");
        hex_u16(self.0.cache_mask, &mut output);
        output(b"\r\n");
    }
}

/// Four hexadecimal digits of `value`, the most significant first.
#[cfg(any(test, target_arch = "riscv32"))]
fn hex_u16(value: u16, output: &mut impl FnMut(&[u8])) {
    for shift in [12, 8, 4, 0] {
        let nibble = ((value >> shift) & 0xf) as u8;
        // A nibble is always an ASCII hexadecimal digit.
        let digit = if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + (nibble - 10)
        };
        output(core::slice::from_ref(&digit));
    }
}

#[cfg(any(test, target_arch = "riscv32"))]
struct SlowClockRecord(oer_soc_espressif_family_boot::slow_clock::SlowClockRate);

#[cfg(any(test, target_arch = "riscv32"))]
impl SlowClockRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        output(b"OER_BOOT rc-slow hz=");
        decimal(self.0.rate().get() as usize, &mut output);
        output(b" crystal-cycles=");
        decimal(self.0.crystal_cycles() as usize, &mut output);
        output(b" slow-cycles=");
        decimal(self.0.slow_cycles() as usize, &mut output);
        output(b"\r\n");
    }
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
    SourceCrc,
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
    SourceCrc {
        expected: u32,
        observed: u32,
    },
    DestinationCrc {
        expected: u32,
        observed: u32,
    },
    /// The boot's deadline passed between two blocks of a stretch.
    Deadline(oer_soc_espressif_family_boot::wait::WaitFailure),
}

impl StageError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::PsramRegion => "psram-init",
            Self::PsramProbe => "psram-probe",
            Self::ShortHeader => "short-header",
            Self::Header => "header",
            Self::PayloadLength => "payload-length",
            Self::SourceCrc { .. } => "source-crc",
            Self::DestinationCrc { .. } => "destination-crc",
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

/// Probe `psram`, validate and copy `payload`, zero its BSS and check the copy.
/// Header addresses are offsets within `layout.psram`; `psram` lends that
/// complete region. The chip bootstrap checks the slice's physical base and
/// the source's flash mapping before staging proceeds past the probe.
///
/// Writes stay ordered: two volatile u32 probe words, payload copy, BSS zero,
/// then volatile destination CRC reads. `report` observes each completed step.
///
/// # Errors
///
/// Returns a typed region, header, length or checksum failure. A failure
/// before the source CRC succeeds leaves payload and BSS untouched.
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
    stage_in_blocks::<PAYLOAD_BLOCK>(layout, payload, psram, deadline, report)
}

/// The bytes the payload's copy, its BSS's zeroing and each checksum handle
/// between two checks of the boot's deadline: past the deadline at most one
/// block runs.
const PAYLOAD_BLOCK: usize = 4096;

/// [`stage`] in blocks of `BLOCK` bytes, each stretch checking the boot's
/// deadline before every block.
fn stage_in_blocks<'a, const BLOCK: usize>(
    layout: &Layout,
    payload: &[u8],
    psram: &'a mut [u8],
    deadline: &BootDeadline<'_, impl Clock<Boot>>,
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
    let source_crc = payload_crc32::<BLOCK>(payload, || check("payload-source-crc"))?;
    if source_crc != header.payload_crc32 {
        return Err(StageError::SourceCrc {
            expected: header.payload_crc32,
            observed: source_crc,
        });
    }
    report(StageProgress::SourceCrc);

    let destination = psram
        .get_mut(validated.payload.clone())
        .ok_or(StageError::Header)?;
    // The validated range and payload have the same checked length. Zip
    // copies that complete range without a panicking slice-copy entry point,
    // each block as one copy, by words where both lie on them.
    for (block, source) in blocks_mut::<BLOCK>(destination).zip(blocks::<BLOCK>(payload)) {
        check("payload-copy")?;
        for (byte, &source) in block.iter_mut().zip(source) {
            *byte = source;
        }
    }
    let bss = psram.get_mut(validated.bss).ok_or(StageError::Header)?;
    for block in blocks_mut::<BLOCK>(bss) {
        check("payload-bss")?;
        block.fill(0);
    }
    let destination = psram.get_mut(validated.payload).ok_or(StageError::Header)?;
    let destination_crc = payload_crc32::<BLOCK>(destination, || check("payload-destination-crc"))?;
    if destination_crc != header.payload_crc32 {
        return Err(StageError::DestinationCrc {
            expected: header.payload_crc32,
            observed: destination_crc,
        });
    }
    report(StageProgress::DestinationCrc);
    Ok(Staged {
        payload: destination,
        entry: header.entry as usize,
    })
}

/// Report `PASS handoff=stage2`, run the final boot writes and enter the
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
pub(crate) unsafe fn hand_off<C: EarlyText, const ENTRY: usize>(
    console: &mut C,
    published: Published<'_>,
    finish_boot: impl FnOnce(),
) -> ! {
    let staged = published.image();
    let payload_end = staged.load_address().checked_add(staged.payload_len());
    if staged.entry != ENTRY
        || !payload_end.is_some_and(|end| (staged.load_address()..end).contains(&ENTRY))
    {
        fail(console, "OER_BOOT bootstrap=FAIL reason=entry-mismatch\r\n");
    }
    crate::stage_word::reached(BootStage::Handoff);
    named(
        console,
        Line::Handoff,
        "OER_BOOT bootstrap=PASS",
        " handoff=stage2",
    );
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
    let mut crc = RecordCrc32::with_field_at(CRC_OFFSET);
    for block in blocks::<BLOCK>(payload) {
        check()?;
        let (before, words, after) = bytemuck::pod_align_to::<u8, u32>(block);
        before.iter().for_each(|byte| crc.push(read_volatile(byte)));
        for word in words {
            read_volatile(word)
                .to_le_bytes()
                .into_iter()
                .for_each(|octet| crc.push(octet));
        }
        after.iter().for_each(|byte| crc.push(read_volatile(byte)));
    }
    Ok(crc.finish())
}

/// Report the typed cold-boot failure, retaining its observed density, and halt.
#[cfg(target_arch = "riscv32")]
pub fn fail_boot(
    console: &mut impl EarlyText,
    error: oer_soc_espressif_family_boot::BootFailure,
) -> ! {
    record(console, |text| {
        BootFailureRecord(error).write(|octets| text.push(octets))
    });
    halt()
}

#[cfg(any(test, target_arch = "riscv32"))]
struct BootFailureRecord(oer_soc_espressif_family_boot::BootFailure);

#[cfg(any(test, target_arch = "riscv32"))]
impl BootFailureRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        use oer_soc_espressif_family_boot::{BootFailure, psram::PsramFailure};

        output(b"OER_BOOT bootstrap=FAIL reason=");
        output(self.0.reason().as_bytes());
        match self.0 {
            BootFailure::Psram(PsramFailure::DensityMismatch { found }) => {
                output(b" found=");
                decimal(found as usize, &mut output);
            }
            BootFailure::Psram(PsramFailure::UnsupportedDensity(code)) => {
                output(b" code=");
                decimal(code as usize, &mut output);
            }
            BootFailure::Psram(PsramFailure::ReadWindow { found, sensor }) => {
                match found {
                    Some(window) => {
                        output(b" first=");
                        decimal(usize::from(window.first), &mut output);
                        output(b" last=");
                        decimal(usize::from(window.last), &mut output);
                    }
                    None => output(b" window=none"),
                }
                output(b" tsens=");
                decimal(usize::from(sensor.0), &mut output);
            }
            BootFailure::Pma(failure) => {
                for (name, value) in [
                    (&b" index="[..], failure.index),
                    (b" written=", failure.written),
                    (b" read=", failure.read),
                ] {
                    output(name);
                    decimal(value as usize, &mut output);
                }
            }
            _ => {}
        }
        if let Some(wait) = self.0.wait() {
            output(b" wait=");
            output(wait.as_bytes());
        }
        output(b"\r\n");
    }
}

#[cfg(any(test, target_arch = "riscv32"))]
fn decimal(mut value: usize, output: &mut impl FnMut(&[u8])) {
    // At most one decimal digit per bit, on both the host and the chip.
    let mut digits = [b'0'; usize::BITS as usize];
    let mut first = digits.len();
    for digit in digits.iter_mut().rev() {
        first -= 1;
        *digit = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for digit in digits.iter().skip(first) {
        output(core::slice::from_ref(digit));
    }
}

/// Report a typed staging failure and halt the bootstrap.
#[cfg(target_arch = "riscv32")]
pub fn fail_stage(console: &mut impl EarlyText, error: StageError) -> ! {
    record(console, |text| {
        StageErrorRecord(error).write(|octets| text.push(octets))
    });
    halt()
}

#[cfg(any(test, target_arch = "riscv32"))]
struct StageErrorRecord(StageError);

#[cfg(any(test, target_arch = "riscv32"))]
impl StageErrorRecord {
    fn write(self, mut output: impl FnMut(&[u8])) {
        output(b"OER_BOOT bootstrap=FAIL reason=");
        output(self.0.reason().as_bytes());
        if let StageError::SourceCrc { expected, observed } = self.0 {
            for (name, word) in [(&b" expected="[..], expected), (b" observed=", observed)] {
                output(name);
                let [high1, high0, low1, low0] = word.to_be_bytes();
                hex_u16(u16::from_be_bytes([high1, high0]), &mut output);
                hex_u16(u16::from_be_bytes([low1, low0]), &mut output);
            }
        }
        if let StageError::Deadline(failure) = self.0 {
            output(b" wait=");
            output(failure.wait().as_bytes());
        }
        output(b"\r\n");
    }
}

/// Print `message` through the early writer `C` and halt.
#[cfg(target_arch = "riscv32")]
pub fn fail(console: &mut impl EarlyText, message: &'static str) -> ! {
    record(console, |text| text.push(message.as_bytes()));
    halt()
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
