use super::*;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;
use oer_soc_espressif_family_boot::wait::{BootBudget, WaitFailure};
use oer_soc_espressif_family_contracts_layout::{Region, stage_two};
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
fn a_deadline_passed_before_the_payload_s_checksum_stops_the_stage_before_it() {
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
        StageError::Deadline(WaitFailure::DeadlineExceeded("payload-source-crc"))
    );
    assert_eq!(progress, [StageProgress::Psram]);
    assert!(psram[512..].iter().all(|byte| *byte == 0x5a));
}

#[test]
fn the_copy_checks_the_deadline_before_every_block_and_stops_at_the_block_after_it() {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 256];
    let psram = bytemuck::cast_slice_mut(&mut words);
    let clock: VirtualClock = VirtualClock::new();
    let ticking = Ticking(&clock);
    // Six checks fit: the start's read, the source checksum's four blocks
    // of sixteen bytes, and the copy's first block.
    let deadline = BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(
        &ticking,
        BootBudget::below(Duration::from_millis(6), Duration::from_secs(1)).expect("a budget"),
    );
    assert_eq!(
        stage_in_blocks::<16>(&LAYOUT, &payload, psram, &deadline, |_| {})
            .expect_err("the deadline passed"),
        StageError::Deadline(WaitFailure::DeadlineExceeded("payload-copy"))
    );
    // The first block was copied, the second was not.
    assert_eq!(psram[512..528], payload[..16]);
    assert!(psram[528..].iter().all(|byte| *byte == 0x5a));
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
        |_| {},
    )
    .expect("valid image");
    assert_eq!(staged.payload_len(), payload.len());
    let staged = stage_in_blocks::<5>(
        &LAYOUT,
        &payload,
        bytemuck::cast_slice_mut(&mut blocks),
        &deadline,
        |_| {},
    )
    .expect("valid image");
    assert_eq!(staged.payload_len(), payload.len());
    assert_eq!(whole, blocks);
}

#[test]
fn a_deadline_failure_names_its_reason() {
    assert_eq!(
        StageError::Deadline(WaitFailure::DeadlineExceeded("payload-copy")).reason(),
        "boot-deadline"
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
    stacks: Region::new(0x5000_0000, 1024).expect("fixture region"),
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
    payload[stage_two::CRC_OFFSET..stage_two::CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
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
    assert_eq!(staged.load_address(), expected_address);
    assert_eq!(staged.payload_len(), payload.len());
    assert_eq!(staged.entry(), LAYOUT.psram.origin() as usize + 512 + 48);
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
        [
            StageProgress::Psram,
            StageProgress::SourceCrc,
            StageProgress::DestinationCrc
        ]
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
        .publish(|start, bytes| {
            asked.push((start, bytes));
            Ok::<_, WaitFailure>(())
        })
        .expect("the publication ended");
    assert_eq!(asked, [(start, payload.len())]);
    let image = published.image();
    assert_eq!((image.load_address(), image.entry()), (start, entry));
    assert_eq!(image.payload, payload);
}

#[test]
fn a_failed_publication_is_its_own_failure_and_leaves_no_image_to_enter() {
    let payload = image();
    let mut words = [0x5a5a_5a5a_u32; 256];
    let psram: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    let staged = staged_in_time(&LAYOUT, &payload, psram, |_| {}).expect("valid image");
    let failure = staged
        .publish(|_, _| Err(WaitFailure::TimedOut("cache-sync")))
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

#[test]
fn a_bad_source_crc_is_a_typed_error_before_copy_or_bss_zeroing() {
    let mut payload = image();
    let expected = crc(&payload);
    payload[63] ^= 1;
    let observed = crc(&payload);
    let mut words = [0x5a5a_5a5a_u32; 256];
    let psram = bytemuck::cast_slice_mut(&mut words);
    let mut progress = Vec::new();
    assert_eq!(
        staged_in_time(&LAYOUT, &payload, psram, |step| progress.push(step)).expect_err("bad CRC"),
        StageError::SourceCrc { expected, observed }
    );
    assert!(psram[512..].iter().all(|byte| *byte == 0x5a));
    assert_eq!(progress, [StageProgress::Psram]);
}

#[test]
fn crc_reads_the_slice_and_ignores_its_stored_checksum() {
    assert_eq!(crc(b"123456789"), 0xcbf4_3926);
    let mut payload = image();
    let expected = crc(&payload);
    payload[stage_two::CRC_OFFSET..stage_two::CRC_OFFSET + 4].fill(0xff);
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
#[test]
fn boot_failure_records_retain_the_typed_density_in_bytes() {
    use oer_soc_espressif_family_boot::{BootFailure, psram::PsramFailure};

    assert_eq!(
        boot_failure_record(BootFailure::Psram(PsramFailure::DensityMismatch {
            found: 8 * 1024 * 1024
        })),
        "OER_BOOT bootstrap=FAIL reason=psram-density-mismatch found=8388608\r\n"
    );
    assert_eq!(
        boot_failure_record(BootFailure::Psram(PsramFailure::UnsupportedDensity(2))),
        "OER_BOOT bootstrap=FAIL reason=psram-density-unknown code=2\r\n"
    );
}

#[test]
fn boot_failure_records_preserve_the_named_wait() {
    use oer_soc_espressif_family_boot::{BootFailure, WaitFailure};

    assert_eq!(
        boot_failure_record(BootFailure::Wait(WaitFailure::TimedOut("spi-command"))),
        "OER_BOOT bootstrap=FAIL reason=boot-wait-timeout wait=spi-command\r\n"
    );
}

fn boot_failure_record(error: oer_soc_espressif_family_boot::BootFailure) -> std::string::String {
    let mut bytes = Vec::new();
    super::BootFailureRecord(error).write(|chunk| bytes.extend_from_slice(chunk));
    std::string::String::from_utf8(bytes).expect("ASCII boot failure")
}

#[test]
fn a_flash_failure_is_its_reason() {
    use oer_soc_espressif_family_boot::FlashFailure;
    assert_eq!(
        boot_failure_record(FlashFailure::NoStableWindow.into()),
        "OER_BOOT bootstrap=FAIL reason=flash-no-stable-window\r\n",
    );
}

#[test]
fn a_pma_readback_failure_keeps_the_write_and_both_values() {
    use oer_soc_espressif_family_boot::PmaReadback;
    assert_eq!(
        boot_failure_record(
            PmaReadback {
                index: 0x103,
                written: 0x0b80_0000,
                read: 0,
            }
            .into()
        ),
        "OER_BOOT bootstrap=FAIL reason=pma-readback index=259 written=192937984 read=0\r\n",
    );
}

#[test]
fn the_used_harts_are_a_constant_of_the_payload() {
    const SHORT: u32 = runtime_harts(&[0; 4]);
    assert_eq!(SHORT, 0, "a stand-in payload opens no secondary");
    let payload = image();
    assert_eq!(runtime_harts(&payload), 1);
}

#[test]
fn the_slow_clock_s_record_prints_its_rate_and_its_count() {
    use oer_soc_espressif_family_boot::{BootFailure, SlowClockFailure, slow_clock::SlowClockRate};
    let crystal = oer_portable_values_counter::Hertz::new(40_000_000).expect("the crystal's rate");
    let rate = SlowClockRate::counted(
        crystal,
        oer_portable_values_bounded::bits::U32::<15>::constant::<1024>(),
        oer_portable_values_bounded::bits::U32::<25>::constant::<301_176>(),
    )
    .expect("a count");
    let mut bytes = Vec::new();
    super::SlowClockRecord(rate).write(|chunk| bytes.extend_from_slice(chunk));
    assert_eq!(
        std::string::String::from_utf8(bytes).expect("ASCII record"),
        "OER_BOOT rc-slow hz=136000 crystal-cycles=301176 slow-cycles=1024\r\n"
    );
    assert_eq!(
        boot_failure_record(BootFailure::SlowClock(SlowClockFailure::Timeout)),
        "OER_BOOT bootstrap=FAIL reason=slow-clock-timeout\r\n"
    );
}

/// A line as it goes out, through the place it is put together in.
fn line(write: impl FnOnce(&mut crate::line::Text)) -> std::string::String {
    let mut text = crate::line::Text::new();
    write(&mut text);
    std::string::String::from_utf8(text.octets().to_vec()).expect("ASCII record")
}

#[test]
fn the_record_of_where_the_boot_hart_stood_gives_its_address() {
    assert_eq!(
        line(|text| super::StoodRecord(0x2f00_31b2).write(|octets| text.push(octets))),
        "OER_BOOT stood hart0=0x2f0031b2\r\n"
    );
}

/// Each of them with its largest values goes out whole: its end is there.
#[test]
fn the_longest_lines_fit_the_place_they_are_put_together_in() {
    use oer_soc_espressif_family_boot::{BootFailure, PmaReadback};
    let pma = line(|text| {
        super::BootFailureRecord(BootFailure::Pma(PmaReadback {
            index: u32::MAX,
            written: u32::MAX,
            read: u32::MAX,
        }))
        .write(|octets| text.push(octets));
    });
    let crc = line(|text| {
        super::StageErrorRecord(StageError::SourceCrc {
            expected: u32::MAX,
            observed: 0x1234_abcd,
        })
        .write(|octets| text.push(octets));
    });
    assert!(crc.ends_with("reason=source-crc expected=ffffffff observed=1234abcd\r\n"));
    assert!(pma.ends_with(" read=4294967295\r\n"), "{pma}");
    let deadline = line(|text| {
        super::StageErrorRecord(StageError::Deadline(WaitFailure::DeadlineExceeded(
            "payload-destination-crc",
        )))
        .write(|octets| text.push(octets));
    });
    assert!(deadline.ends_with(" wait=payload-destination-crc\r\n"));
}

#[test]
fn a_line_past_its_place_loses_its_end_alone() {
    let long = line(|text| {
        text.push(&[b'a'; 100]);
        text.push(&[b'b'; 100]);
        text.push(b"c");
    });
    assert_eq!(long.len(), 128);
    assert!(long.ends_with('b'));
}

#[test]
fn the_flash_timing_record_names_the_candidate_and_both_masks() {
    let mut bytes = Vec::new();
    super::FlashTimingRecord(oer_soc_espressif_family_boot::flash::FlashTiming {
        index: 7,
        direct_mask: 0x0ff0,
        cache_mask: 0x03c0,
    })
    .write(|chunk| bytes.extend_from_slice(chunk));
    assert_eq!(
        std::string::String::from_utf8(bytes).expect("ASCII record"),
        "OER_BOOT flash-timing index=7 direct=0x0ff0 cache=0x03c0\r\n"
    );
}

#[test]
fn the_supply_s_line_names_the_level_taken_and_the_codes_read() {
    use oer_soc_espressif_family_boot::psram::{SupplyCodes, SupplyTaken};
    let line = |taken| {
        let mut text = std::vec::Vec::new();
        SupplyRecord(taken).write(|bytes| text.extend_from_slice(bytes));
        std::string::String::from_utf8(text).unwrap()
    };
    assert_eq!(
        line(SupplyTaken::Computed),
        "OER_BOOT psram-supply=computed\r\n"
    );
    assert_eq!(
        line(SupplyTaken::Measured(SupplyCodes {
            reference: 7,
            multiplier: 4,
        })),
        "OER_BOOT psram-supply=measured reference=7 multiplier=4\r\n"
    );
    assert_eq!(
        line(SupplyTaken::Refused(SupplyCodes {
            reference: 15,
            multiplier: 1,
        })),
        "OER_BOOT psram-supply=refused reference=15 multiplier=1\r\n"
    );
}

#[test]
fn the_voltage_s_line_names_what_drives_and_what_the_loop_came_to() {
    use oer_soc_espressif_family_boot::voltage::{CoreVoltage, LoopStarted};
    let line = |by| {
        let mut text = std::vec::Vec::new();
        VoltageRecord(by).write(|bytes| text.extend_from_slice(bytes));
        std::string::String::from_utf8(text).unwrap()
    };
    assert_eq!(line(CoreVoltage::Fixed), "OER_BOOT core-voltage=fixed\r\n");
    assert_eq!(
        line(CoreVoltage::Automatic(LoopStarted {
            harts: 23,
            lp_system: 31,
            count: 148,
        })),
        "OER_BOOT core-voltage=automatic harts=23 lp-system=31 count=148\r\n"
    );
}

#[test]
fn the_bias_references_line_says_whose_code_it_is_and_how_many_calibrations() {
    use oer_soc_espressif_family_boot::bias::BiasTaken;
    let line = |taken| {
        let mut text = Vec::new();
        BiasRecord(taken).write(|bytes| text.extend_from_slice(bytes));
        std::string::String::from_utf8(text).unwrap()
    };
    assert_eq!(
        line(BiasTaken::Maker { code: 79 }),
        "OER_BOOT bias-reference=efuse code=79\r\n"
    );
    assert_eq!(
        line(BiasTaken::Own {
            code: 87,
            calibrations: 1
        }),
        "OER_BOOT bias-reference=own code=87 calibrations=1\r\n"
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
    use oer_soc_espressif_family_contracts_layout::starts::PsramRead;
    let window = ReadWindow { first: 7, last: 22 };
    let taken = ReadPointTaken {
        window,
        chosen: 15,
        sensor: SensorCode(69),
    };
    let mut line = std::vec::Vec::new();
    ReadPointRecord(taken).write(|octets| line.extend_from_slice(octets));
    assert_eq!(
        core::str::from_utf8(&line).unwrap(),
        "OER_BOOT psram-window first=7 last=22 chosen=15 tsens=69\r\n"
    );
    assert_eq!(
        psram_told(Ok(taken)),
        Some(PsramRead::At {
            first: 7,
            last: 22,
            chosen: 15,
            sensor: 69
        })
    );
    for (found, said, told) in [
        (
            Some(window),
            "first=7 last=22",
            PsramRead::TooNarrow {
                first: 7,
                last: 22,
                sensor: 5,
            },
        ),
        (None, "window=none", PsramRead::Nowhere { sensor: 5 }),
    ] {
        let failure = BootFailure::Psram(PsramFailure::ReadWindow {
            found,
            sensor: SensorCode(5),
        });
        let mut line = std::vec::Vec::new();
        BootFailureRecord(failure).write(|octets| line.extend_from_slice(octets));
        assert_eq!(
            core::str::from_utf8(&line).unwrap(),
            std::format!("OER_BOOT bootstrap=FAIL reason=psram-read-window {said} tsens=5\r\n")
        );
        assert!(line.len() <= 128, "a record holds the line");
        assert_eq!(psram_told(Err(failure)), Some(told));
    }
    assert_eq!(psram_told(Err(BootFailure::CounterLatch)), None);
}
