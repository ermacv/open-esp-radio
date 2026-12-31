use super::*;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;
use oer_portable_values_checksum::RecordCrc32;
use oer_soc_espressif_family_boot::wait::{BootBudget, WaitFailure};
use oer_soc_espressif_family_memory_map::Region;
use oer_soc_espressif_family_stage_two as stage_two;
use std::vec::Vec;

/// A second of boot budget below a watchdog of two.
fn budget() -> BootBudget {
    BootBudget::below(Duration::from_secs(1), Duration::from_secs(2)).expect("a budget")
}

/// [`stage`] under a deadline that does not pass.
fn staged_in_time<'a>(
    layout: &Layout,
    payload: &[u8],
    psram: &'a mut [u8],
    report: impl FnMut(StageProgress),
) -> Result<Staged<'a>, StageError> {
    let clock: VirtualClock = VirtualClock::new();
    let boot = clock.lent();
    stage(
        layout,
        payload,
        psram,
        &BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&boot, budget()),
        report,
    )
}

/// The payload's checksum without a deadline in the way.
fn crc(payload: &[u8]) -> u32 {
    payload_crc32::<PAYLOAD_BLOCK>(payload, || Ok(())).expect("no check refuses")
}

/// Virtual time that moves a millisecond at every read: each check of the
/// deadline spends one.
struct Ticking<'a>(&'a VirtualClock);

impl Clock<oer_soc_espressif_family_boot::wait::Boot> for Ticking<'_> {
    fn now(&self) -> oer_soc_espressif_family_boot::wait::BootInstant {
        let now = self
            .0
            .advance(Duration::from_millis(1))
            .expect("the test's virtual time does not overflow");
        oer_soc_espressif_family_boot::wait::BootInstant::from_micros(now.as_micros())
    }
}

#[test]
fn a_deadline_passed_before_the_copy_stops_the_stage_before_it() {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 256];
    let psram = bytemuck::cast_slice_mut(&mut words);
    let clock: VirtualClock = VirtualClock::new();
    let boot = clock.lent();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&boot, budget());
    clock
        .advance(Duration::from_secs(1))
        .expect("the virtual clock advances");
    let mut progress = Vec::new();
    assert_eq!(
        stage(&LAYOUT, &payload, psram, &deadline, |step| progress
            .push(step))
        .expect_err("the deadline passed"),
        StageError::Deadline(WaitFailure::DeadlineExceeded("payload-copy"))
    );
    assert_eq!(progress, [StageProgress::Psram]);
    assert!(psram[512..].iter().all(|byte| *byte == 0x5a));
}

/// The stage in blocks of sixteen octets with time for `checks` of the deadline and the start's
/// own read: what stopped it, and the region behind it.
fn stopped_after(checks: u32) -> (StageError, [u32; 256]) {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 256];
    let clock: VirtualClock = VirtualClock::new();
    let ticking = Ticking(&clock);
    let deadline = BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(
        &ticking,
        BootBudget::below(Duration::from_millis(checks + 1), Duration::from_secs(1))
            .expect("a budget"),
    );
    let stopped = stage_in_blocks::<16>(
        &LAYOUT,
        &payload,
        bytemuck::cast_slice_mut(&mut words),
        &deadline,
        copy_block,
        |_| {},
    )
    .expect_err("the deadline passed");
    (stopped, words)
}

/// The image has four blocks to copy, one to zero and four to sum.
#[test]
fn the_deadline_is_checked_before_every_block_of_each_stretch() {
    let deadline = |stretch| StageError::Deadline(WaitFailure::DeadlineExceeded(stretch));
    let payload = image();
    for checks in 1..=3 {
        let (stopped, words) = stopped_after(checks);
        assert_eq!(stopped, deadline("payload-copy"));
        let psram: &[u8] = bytemuck::cast_slice(&words);
        let copied = 512 + 16 * checks as usize;
        assert_eq!(psram[512..copied], payload[..copied - 512]);
        assert!(psram[copied..].iter().all(|byte| *byte == 0x5a));
    }
    assert_eq!(stopped_after(4).0, deadline("payload-bss"));
    for checks in 5..=8 {
        assert_eq!(stopped_after(checks).0, deadline("payload-destination-crc"));
    }
}

#[test]
fn a_stage_in_small_blocks_copies_what_one_block_copies() {
    let payload = image();
    let mut whole = [0x5a5a_5a5a_u32; 256];
    let mut blocks = [0x5a5a_5a5a_u32; 256];
    let clock: VirtualClock = VirtualClock::new();
    let boot = clock.lent();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&boot, budget());
    let staged = stage_in_blocks::<PAYLOAD_BLOCK>(
        &LAYOUT,
        &payload,
        bytemuck::cast_slice_mut(&mut whole),
        &deadline,
        copy_block,
        |_| {},
    )
    .expect("valid image");
    assert_eq!(staged.payload().len(), payload.len());
    let staged = stage_in_blocks::<5>(
        &LAYOUT,
        &payload,
        bytemuck::cast_slice_mut(&mut blocks),
        &deadline,
        copy_block,
        |_| {},
    )
    .expect("valid image");
    assert_eq!(staged.payload().len(), payload.len());
    assert_eq!(whole, blocks);
}

#[test]
fn a_deadline_failure_names_its_reason() {
    assert_eq!(
        StageError::Deadline(WaitFailure::DeadlineExceeded("payload-copy")).reason(),
        text!("boot-deadline")
    );
}

const LAYOUT: Layout = Layout {
    sram: Region::new(0x1000, 0x1000).expect("fixture region"),
    bootstrap_sram: Region::new(0x1000, 0xc00).expect("fixture region"),
    second_stage_loader_start: 0x1800,
    flash_xip: Region::new(0x4000_0000, 0x1000).expect("fixture region"),
    psram: Region::new(0x5000_0000, 1024).expect("fixture region"),
    bootstrap_psram_bytes: 512,
    mmu_page_bytes: 512,
    image_segment_header_bytes: 16,
    retained: Region::new(0x2000, 16).expect("fixture region"),
    retained_reserved_tail: 0,
    boot_stage_word: 0x200c,
    analysis_stack_bytes: 16,
    analysis_isr_stack_bytes: 16,
    harts: 1,
    boot_hart: 0,
    flash_tuning_reference_bytes: 0,
    bootstrap_flash_text: Region::new(0x4000_0010, 0xff0).expect("fixture region"),
    runtime_psram: Region::new(0x5000_0200, 512).expect("fixture region"),
};

fn image() -> [u8; 64] {
    let mut payload = [0xa5; 64];
    let load_address = LAYOUT.runtime_psram.origin();
    let header = RuntimeHeader {
        magic: stage_two::MAGIC,
        abi_version: stage_two::ABI_VERSION,
        load_address,
        entry: load_address + 48,
        payload_end: load_address + 64,
        bss_start: load_address + 72,
        bss_end: load_address + 88,
        header_size: stage_two::HEADER_BYTES as u32,
        text_start: load_address + 48,
        text_end: load_address + 64,
        harts: 1,
        payload_crc32: 0,
    };
    payload[..stage_two::HEADER_BYTES].copy_from_slice(&header.to_le_bytes());
    let crc = RecordCrc32::of(&payload, stage_two::CRC_OFFSET);
    payload[crc_field()].copy_from_slice(&crc.to_le_bytes());
    payload
}

#[test]
fn stage_copies_payload_clears_only_bss_and_reports_in_order() {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 256];
    let psram: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    let expected_address = psram.as_ptr() as usize + 512;
    let mut progress = Vec::new();
    let staged =
        staged_in_time(&LAYOUT, &payload, psram, |step| progress.push(step)).expect("valid image");
    assert_eq!(staged.payload().as_ptr().addr(), expected_address);
    assert_eq!(
        staged.entry(),
        Address::new(LAYOUT.psram.origin() + 512 + 48)
    );
    assert_eq!(staged.payload, payload);
    // End the payload loan before inspecting the rest of the region.
    let _ = staged;
    assert_eq!(&psram[512..576], &payload);
    assert!(psram[576..584].iter().all(|byte| *byte == 0x5a));
    assert!(psram[584..600].iter().all(|byte| *byte == 0));
    assert!(psram[600..].iter().all(|byte| *byte == 0x5a));
    assert!(psram[..0x100].iter().all(|byte| *byte == 0x5a));
    assert_eq!(&psram[0x100..0x104], &0x31a5_c33c_u32.to_ne_bytes());
    assert_eq!(&psram[0x104..0x108], &0xc35a_3cc3_u32.to_ne_bytes());
    assert!(psram[0x108..512].iter().all(|byte| *byte == 0x5a));
    assert_eq!(
        progress,
        [StageProgress::Psram, StageProgress::DestinationCrc]
    );
}

#[test]
fn a_staged_image_is_published_once_by_its_own_range_and_stays_the_image_to_enter() {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 256];
    let psram: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    let start = psram.as_ptr() as usize + 512;
    let staged = staged_in_time(&LAYOUT, &payload, psram, |_| {}).expect("valid image");
    let entry = staged.entry();
    let mut asked = Vec::new();
    let published = staged
        .publish(|copied| {
            asked.push((copied.as_ptr().addr(), copied.len()));
            Ok::<_, WaitFailure>(())
        })
        .expect("the publication ended");
    assert_eq!(asked, [(start, payload.len())]);
    let image = published.image();
    assert_eq!(
        (image.payload().as_ptr().addr(), image.entry()),
        (start, entry)
    );
    assert_eq!(image.payload, payload);
}

#[test]
fn a_failed_publication_is_its_own_failure_and_leaves_no_image_to_enter() {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 256];
    let psram: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    let staged = staged_in_time(&LAYOUT, &payload, psram, |_| {}).expect("valid image");
    let failure = staged
        .publish(|_| Err(WaitFailure::TimedOut("cache-sync")))
        .expect_err("nothing to enter");
    assert_eq!(failure, WaitFailure::TimedOut("cache-sync"));
}

#[test]
fn truncated_payloads_return_typed_errors_without_touching_the_destination() {
    let payload = image();
    for (length, expected) in [
        (stage_two::HEADER_BYTES - 1, StageError::ShortHeader),
        (63, StageError::PayloadLength),
    ] {
        let mut words = [0x5a5a_5a5a_u32; 256];
        let psram = bytemuck::cast_slice_mut(&mut words);
        let error = staged_in_time(&LAYOUT, &payload[..length], psram, |_| {})
            .expect_err("truncated payload");
        assert_eq!(error, expected);
        assert!(psram[512..].iter().all(|byte| *byte == 0x5a));
    }
}

/// The stage of `payload` with each block copied by `copy`: its failure, and what it reported.
fn refused_copy(
    payload: &[u8],
    copy: impl Fn(&mut [u8], &[u8]),
) -> (StageError, Vec<StageProgress>) {
    let mut words = [0x5a5a_5a5a_u32; 256];
    let clock: VirtualClock = VirtualClock::new();
    let boot = clock.lent();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&boot, budget());
    let mut progress = Vec::new();
    // What is entered is a `Staged` published, and a failure has none.
    let failure = stage_in_blocks::<16>(
        &LAYOUT,
        payload,
        bytemuck::cast_slice_mut(&mut words),
        &deadline,
        copy,
        |step| progress.push(step),
    )
    .expect_err("no image to enter");
    (failure, progress)
}

/// An octet that is wrong in the flash is wrong in the copy too, and the flash's own checksum
/// says whose it is. One that the copy alone has is not the flash's.
#[test]
fn a_wrong_flash_and_a_wrong_copy_are_told_apart_and_neither_gives_an_image() {
    let good = image();
    let expected = crc(&good);
    for wrong in [stage_two::HEADER_BYTES, 63] {
        let mut bad = good;
        bad[wrong] ^= 1;
        let observed = crc(&bad);
        assert_ne!(observed, expected);
        assert_eq!(
            refused_copy(&bad, copy_block),
            (
                StageError::SourceCrc { expected, observed },
                [StageProgress::Psram].into()
            )
        );
        let slips = |block: &mut [u8], source: &[u8]| {
            copy_block(block, source);
            if source.as_ptr_range().contains(&&raw const good[wrong]) {
                block[wrong % 16] ^= 1;
            }
        };
        assert_eq!(
            refused_copy(&good, slips),
            (
                StageError::DestinationCrc { expected, observed },
                [StageProgress::Psram].into()
            )
        );
    }
}

#[test]
fn crc_reads_the_slice_and_ignores_its_stored_checksum() {
    assert_eq!(crc(b"123456789"), 0xcbf4_3926);
    let mut payload = image();
    let expected = crc(&payload);
    payload[crc_field()].fill(0xff);
    assert_eq!(crc(&payload), expected);
}

#[test]
fn malformed_header_ranges_are_rejected_before_copying() {
    for change in [
        |header: &mut RuntimeHeader| header.load_address = u32::MAX,
        |header: &mut RuntimeHeader| header.payload_end = header.load_address,
        |header: &mut RuntimeHeader| header.bss_start = header.payload_end - 1,
        |header: &mut RuntimeHeader| header.bss_end = LAYOUT.psram.end() + 1,
        |header: &mut RuntimeHeader| header.entry = header.text_end,
        |header: &mut RuntimeHeader| header.text_start = header.load_address,
        |header: &mut RuntimeHeader| header.harts = 0,
        |header: &mut RuntimeHeader| header.harts = 0b11,
    ] {
        let mut payload = image();
        let mut header = RuntimeHeader::from_le_bytes(&payload).expect("header");
        change(&mut header);
        payload[..stage_two::HEADER_BYTES].copy_from_slice(&header.to_le_bytes());
        let mut words = [0x5a5a_5a5a_u32; 256];
        let psram = bytemuck::cast_slice_mut(&mut words);
        assert_eq!(
            staged_in_time(&LAYOUT, &payload, psram, |_| {}).expect_err("bad header"),
            StageError::Header
        );
        assert!(psram[512..].iter().all(|byte| *byte == 0x5a));
    }
}

#[test]
fn a_short_or_unaligned_psram_region_is_rejected_without_writing() {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 257];
    let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    assert_eq!(
        staged_in_time(&LAYOUT, &payload, &mut bytes[..1023], |_| {}).expect_err("short region"),
        StageError::PsramRegion
    );
    assert_eq!(
        staged_in_time(&LAYOUT, &payload, &mut bytes[1..1025], |_| {})
            .expect_err("unaligned region"),
        StageError::PsramRegion
    );
    assert!(bytes.iter().all(|byte| *byte == 0x5a));
}
/// The values of `line`, a word as its number.
fn values(line: &EarlyLine) -> std::string::String {
    use std::string::ToString;
    oer_protocols_host_link_line::Bare::new(line.values())
        .expect("a line")
        .to_string()
}

/// `reason`'s number and `rest`, as [`values`] shows them.
fn told(reason: Text, rest: &str) -> std::string::String {
    std::format!("text {}{rest}", reason.number())
}

/// The next start says both in words where its texts are the refused one's, and by numbers with
/// the table's name where they are another image's.
#[test]
fn a_refused_start_is_told_by_the_next_one() {
    use oer_soc_espressif_family_starts::words::Refused;
    let (step, reason) = (text!("flash-tuning"), text!("boot-wait-timeout"));
    let why = Refused {
        table: 7,
        step: step.number(),
        reason: reason.number(),
    };
    assert_eq!(
        values(&refused_before(Table(7), why)),
        told(step, &std::format!(" {}", told(reason, "")))
    );
    assert_eq!(
        values(&refused_before(Table(8), why)),
        std::format!("{} {} 0x7", step.number(), reason.number())
    );
}

#[test]
fn a_failure_is_told_by_its_reason_and_what_it_observed() {
    use oer_soc_espressif_family_boot::{
        BootFailure, FlashFailure, PmaReadback, WaitFailure, psram::PsramFailure,
    };
    let of = |failure: BootFailure| values(&refused(failure));
    let density = PsramFailure::DensityMismatch { found: 8_388_608 };
    assert_eq!(
        of(BootFailure::Psram(density)),
        told(text!("psram-density-mismatch"), " 8388608")
    );
    assert_eq!(
        of(BootFailure::Psram(PsramFailure::UnsupportedDensity(2))),
        told(text!("psram-density-unknown"), " 2")
    );
    // A wait has its name beside its bound, and it goes as text.
    assert_eq!(
        of(BootFailure::Wait(WaitFailure::TimedOut("spi-command"))),
        told(text!("boot-wait-timeout"), " spi-command")
    );
    assert_eq!(
        of(FlashFailure::NoStableWindow.into()),
        told(text!("flash-no-stable-window"), "")
    );
    let pma = PmaReadback {
        index: 0x103,
        written: 0x0b80_0000,
        read: 0,
    };
    assert_eq!(
        of(pma.into()),
        told(text!("pma-readback"), " 0x103 0xb800000 0x0")
    );
}

#[test]
fn the_used_harts_are_a_constant_of_the_payload() {
    const SHORT: UsedHarts = runtime_harts(&[0; 4]);
    assert_eq!(
        SHORT,
        UsedHarts::NONE,
        "a stand-in payload opens no secondary"
    );
    let payload = image();
    assert_eq!(runtime_harts(&payload), UsedHarts::of_word(1));
}

#[test]
fn what_a_start_writes_is_the_copy_and_the_octets_behind_it() {
    let payload = image();
    // The image's bounds name 16 octets to zero.
    assert_eq!(
        runtime_staged(&payload),
        Offset::of_usize(payload.len() + 16)
    );
    assert_eq!(runtime_staged(&[0; 4]), Some(Offset::WORD));
}

/// A console that keeps the values of each line.
#[derive(Default)]
struct Heard(Vec<std::string::String>);

impl oer_soc_espressif_family_contracts_platform::EarlyLog for Heard {
    fn line(&mut self, line: &EarlyLine) -> oer_soc_espressif_family_contracts_platform::Written {
        self.0.push(values(line));
        oer_soc_espressif_family_contracts_platform::Written::Whole
    }
}

impl BootLog for Heard {
    fn last(&mut self, _: &EarlyLine) -> crate::line::LastLine {
        panic!("no start ends here")
    }
    fn left(
        &self,
    ) -> (
        oer_protocols_host_link_wire::Table,
        oer_protocols_host_link_wire::Before,
    ) {
        panic!("no program is entered here")
    }
}

#[test]
fn a_start_s_lines_have_what_each_step_found() {
    use oer_soc_espressif_family_boot::{
        bias::BiasTaken,
        flash::{Candidate, Candidates, FlashTiming},
        psram::{SupplyCodes, SupplyTaken},
        slow_clock::SlowClockRate,
        voltage::{CoreVoltage, LoopStarted},
    };
    let mut heard = Heard::default();
    let rate = SlowClockRate::counted(
        oer_portable_values_counter::Hertz::constant::<40_000_000>(),
        oer_soc_espressif_family_boot::slow_clock::Counted {
            slow: oer_portable_values_bounded::bits::U32::<15>::constant::<1024>(),
            crystal: oer_portable_values_bounded::bits::U32::<25>::constant::<301_176>(),
        },
    )
    .expect("a count");
    slow_clock_measured(&mut heard, rate);
    bias_taken(&mut heard, BiasTaken::Maker { code: 79 });
    let own = BiasTaken::Own {
        code: 87,
        calibrations: 1,
    };
    bias_taken(&mut heard, own);
    voltage_driven(&mut heard, CoreVoltage::Fixed);
    let driven = LoopStarted {
        harts: 23,
        lp_system: 31,
        count: 148,
    };
    voltage_driven(&mut heard, CoreVoltage::Automatic(driven));
    let codes = SupplyCodes {
        reference: 7,
        multiplier: 4,
    };
    for taken in [
        SupplyTaken::Computed,
        SupplyTaken::Measured(codes),
        SupplyTaken::Refused(codes),
    ] {
        psram_supplied(&mut heard, taken);
    }
    let candidates = |of: core::ops::RangeInclusive<usize>| {
        of.map(|at| Candidate::new(at).expect("a candidate"))
            .fold(Candidates::NONE, Candidates::with)
    };
    let timing = FlashTiming {
        chosen: Candidate::constant::<7>(),
        direct: candidates(4..=11),
        cached: candidates(6..=9),
    };
    flash_tuned(&mut heard, timing);
    reached(&mut heard, BootStage::Psram, Line::Psram);
    assert_eq!(
        heard.0,
        [
            "136000 301176 1024".into(),
            "79".into(),
            "87 1".into(),
            std::string::String::new(),
            "23 31 148".into(),
            told(text!("computed"), ""),
            told(text!("measured"), " 7 4"),
            told(text!("refused"), " 7 4"),
            "7 0xff0 0x3c0".into(),
            told(text!("PSRAM"), ""),
        ]
    );
}

/// The longest name of a wait has room, and a deadline's failure says which it was.
#[test]
fn a_stage_that_failed_tells_what_it_expected_or_which_wait_it_was() {
    let crc = StageError::SourceCrc {
        expected: u32::MAX,
        observed: 0x1234_abcd,
    };
    assert_eq!(
        values(&stage_failure(crc)),
        told(text!("source-crc"), " 0xffffffff 0x1234abcd")
    );
    let copy = StageError::DestinationCrc {
        expected: 1,
        observed: 0x1234_abcd,
    };
    assert_eq!(
        values(&stage_failure(copy)),
        told(text!("destination-crc"), " 0x1 0x1234abcd")
    );
    let late = StageError::Deadline(WaitFailure::DeadlineExceeded("payload-destination-crc"));
    assert_eq!(
        values(&stage_failure(late)),
        told(text!("boot-deadline"), " payload-destination-crc")
    );
}

/// The PSRAM's read point goes on in the start's line and its record; a window that is
/// refused is said on the failure's line and in the record alike, with the die's warmth, and
/// another failure leaves no word of a window.
#[test]
fn a_read_point_is_said_as_it_goes_on_and_as_it_ends_a_start() {
    use oer_soc_espressif_family_boot::{
        BootFailure,
        psram::{PsramFailure, ReadPointTaken, ReadWindow, SensorCode},
    };
    use oer_soc_espressif_family_starts::words::PsramRead;
    let window = ReadWindow { first: 7, last: 22 };
    let taken = ReadPointTaken {
        window,
        chosen: 15,
        sensor: SensorCode(69),
    };
    let mut heard = Heard::default();
    psram_read_at(&mut heard, taken);
    assert_eq!(heard.0, ["7 22 15 69"]);
    assert_eq!(
        psram_told(Ok(taken)),
        Some(PsramRead::At {
            first: 7,
            last: 22,
            chosen: 15,
            sensor: 69
        })
    );
    for (found, said, record) in [
        (
            Some(window),
            " 7 22 5",
            PsramRead::TooNarrow {
                first: 7,
                last: 22,
                sensor: 5,
            },
        ),
        (None, " 5", PsramRead::Nowhere { sensor: 5 }),
    ] {
        let failure = BootFailure::Psram(PsramFailure::ReadWindow {
            found,
            sensor: SensorCode(5),
        });
        assert_eq!(
            values(&refused(failure)),
            told(text!("psram-read-window"), said)
        );
        assert_eq!(psram_told(Err(failure)), Some(record));
    }
    assert_eq!(psram_told(Err(BootFailure::CounterLatch)), None);
}

/// Where the payload has its checksum.
fn crc_field() -> core::ops::Range<usize> {
    let at = usize::try_from(stage_two::CRC_OFFSET.get()).unwrap();
    at..at + 4
}
