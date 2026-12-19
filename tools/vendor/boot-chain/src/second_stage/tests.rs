use super::*;
use alloc::string::ToString;

const S31: &str = include_str!("../../../../../chips/esp32s31/vendor/esp-idf/second-stage.toml");
const C5: &str = include_str!("../../../../../chips/esp32c5/vendor/esp-idf/second-stage.toml");

fn s31() -> SecondStage {
    SecondStage::of("s.toml", S31).unwrap()
}

fn facts() -> oer_tools_chip_facts::Facts {
    oer_tools_chip_facts::tracked::facts("esp32s31").unwrap().0
}

#[test]
fn the_s31_s_second_stage_is_espflash_s_at_one_revision() {
    let stage = s31();
    assert_eq!(stage.revision, "9a97f6c54ec638111ce55cd36581b3c192f15207");
    assert_eq!(stage.loader, Loader::Espflash("4.7.0".into()));
    assert_eq!(stage.partition_table, 0x8000);
    assert_eq!(
        stage.application_header,
        ApplicationHeader {
            mode: FlashMode::Qio,
            frequency_mhz: 80
        }
    );
    assert_eq!(
        stage.memory,
        Some(LoaderMemory {
            mapped_segments: NonZeroU8::new(2).unwrap(),
            application_sram_end: 0x2f07_afc0,
            loader_start: 0x2f06_cfb0,
            retained_reserved_tail: 24,
        })
    );
}

#[test]
fn a_peer_s_second_stage_is_its_own_build_and_states_no_memory() {
    let stage = SecondStage::of("c.toml", C5).unwrap();
    assert_eq!(stage.loader, Loader::Build);
    assert_eq!(stage.memory, None);
    let error = stage.memory().unwrap_err().to_string();
    assert!(error.contains("c.toml states no `[memory]`"), "{error}");
}

#[test]
fn another_schema_a_short_revision_and_an_unknown_key_are_refused() {
    for (text, message) in [
        (S31.replace("schema = 1", "schema = 2"), "schema 2"),
        (
            S31.replace("9a97f6c54ec638111ce55cd36581b3c192f15207", "9a97f6c5"),
            "full lowercase commit id",
        ),
        (
            S31.replace(
                "9a97f6c54ec638111ce55cd36581b3c192f15207",
                "9A97F6C54EC638111CE55CD36581B3C192F15207",
            ),
            "full lowercase commit id",
        ),
        (format!("{S31}partitions = 'p.csv'\n"), "partitions"),
    ] {
        let error = SecondStage::of("s.toml", &text).unwrap_err().to_string();
        assert!(error.contains(message), "{message}: {error}");
        assert!(error.starts_with("s.toml: "), "{error}");
    }
}

#[test]
fn the_bootstrap_s_sram_ends_where_the_second_stage_keeps_the_rest() {
    let facts = facts();
    let memory = facts.memory.as_ref().unwrap();
    let rom = facts.rom.as_ref();
    assert_eq!(
        bootstrap_sram(memory, rom, &s31()).unwrap(),
        Region::new(0x2f00_0000, 0x0007_afc0).unwrap()
    );
    for end in [
        memory.internal_sram.origin(),
        memory.internal_sram.end() + 4,
    ] {
        let mut stage = s31();
        stage.memory.as_mut().unwrap().application_sram_end = end;
        let error = bootstrap_sram(memory, rom, &stage).unwrap_err().to_string();
        assert!(error.contains("application-sram-end"), "{error}");
    }
    let mut stage = s31();
    stage.memory.as_mut().unwrap().loader_start = 0x2f07_afc0 + 4;
    let error = bootstrap_sram(memory, rom, &stage).unwrap_err().to_string();
    assert!(error.contains("loader must start"), "{error}");
    let peer = SecondStage::of("c.toml", C5).unwrap();
    assert!(bootstrap_sram(memory, rom, &peer).is_err());
}

#[test]
fn a_rom_range_kept_until_stage_two_is_refused_in_the_bootstrap_s_sram() {
    let facts = facts();
    let memory = facts.memory.as_ref().unwrap();
    let rom = facts.rom.clone().unwrap();
    let stage = s31();
    let end = bootstrap_sram(memory, Some(&rom), &stage).unwrap().end();

    let mut overlapping = rom.clone();
    let data = overlapping
        .sram
        .iter_mut()
        .find(|range| range.kept == Kept::Bootstrap)
        .unwrap();
    data.start = end - 4;
    let error = bootstrap_sram(memory, Some(&overlapping), &stage)
        .unwrap_err()
        .to_string();
    assert!(error.contains("until stage two starts"), "{error}");

    // A boot stack or a download buffer the image reuses is no conflict.
    let mut reused = rom;
    for range in &mut reused.sram {
        if range.kept != Kept::Bootstrap {
            range.start = range.start.min(end - 0x100);
        }
    }
    assert!(bootstrap_sram(memory, Some(&reused), &stage).is_ok());
    // Without a ROM nothing is kept.
    assert!(bootstrap_sram(memory, None, &stage).is_ok());
}

#[test]
fn the_boot_stage_word_is_the_last_word_below_the_retained_tail() {
    let facts = facts();
    let memory = facts.memory.as_ref().unwrap();
    assert_eq!(boot_stage_word(memory, &s31()).unwrap(), 0x2e00_7fe4);
    let length = memory.retained.unwrap().length();
    let mut stage = s31();
    stage.memory.as_mut().unwrap().retained_reserved_tail = length - 4;
    assert_eq!(
        boot_stage_word(memory, &stage).unwrap(),
        memory.retained.unwrap().origin()
    );
    for tail in [length - 3, 0x1_0000, u32::MAX] {
        stage.memory.as_mut().unwrap().retained_reserved_tail = tail;
        let error = boot_stage_word(memory, &stage).unwrap_err().to_string();
        assert!(
            error.contains("no room for the boot's stage word"),
            "{error}"
        );
    }
    let mut without = memory.clone();
    without.retained = None;
    assert!(boot_stage_word(&without, &s31()).is_err());
}

#[test]
fn each_sdk_states_its_partition_rules() {
    let rules = PartitionFormat {
        application_alignment_bytes: NonZeroU32::new(0x1_0000).unwrap(),
        data_alignment_bytes: NonZeroU32::new(0x1000).unwrap(),
        ota_data_bytes: 0x2000,
    };
    assert_eq!(s31().partitions, rules);
    assert_eq!(SecondStage::of("c5.toml", C5).unwrap().partitions, rules);
    // A second stage without them, or with a zero alignment, is refused.
    let without = S31.replace("[partitions]", "[unknown]");
    assert!(SecondStage::of("s.toml", &without).is_err());
    let zero = S31.replace("data-alignment-bytes = 0x1000", "data-alignment-bytes = 0");
    assert!(SecondStage::of("s.toml", &zero).is_err());
}
