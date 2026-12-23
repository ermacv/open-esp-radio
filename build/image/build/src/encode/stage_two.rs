//! Stage-two image packing, after the chip profile's `[staged.stage-two]`
//! header: the payload CRC-32 is computed with its own field read as zero.
//!
//! The profile data is the host's view of the bootstrap's contract
//! (`oer-soc-espressif-family-contracts-layout`'s `stage_two`), which this generic
//! pipeline does not link; both check the shared fixture
//! `soc/espressif/family/contracts/layout/fixtures/stage-two.txt`, so they agree.
use crate::Result;
use oer_build_chip_facts::StageTwo;
use std::{fs, path::Path};

/// The little-endian word at byte `offset` of `bytes`.
fn word(bytes: &[u8], offset: u32) -> Option<u32> {
    let at = usize::try_from(offset).ok()?;
    let word = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
}

/// The stage-two contract's payload CRC
/// ([`oer_soc_espressif_family_contracts_layout::stage_two::payload_crc32`]) of
/// `payload`, whose checksum field the chip's contract places at
/// `crc_offset`.
fn payload_crc32(payload: &[u8], crc_offset: u32) -> Result<u32> {
    Ok(
        oer_soc_espressif_family_contracts_layout::stage_two::payload_crc32(
            payload,
            usize::try_from(crc_offset)?,
        ),
    )
}

/// Store the payload CRC in the stage-two runtime image at `path` and
/// return it: the thin line of [`pack`], which reads the file, writes it
/// back packed and reads it again to see the CRC survived.
pub fn pack_runtime(header: &StageTwo, path: &Path) -> Result<u32> {
    let mut bytes = fs::read(path)?;
    let crc = pack(header, &mut bytes)?;
    fs::write(path, bytes)?;
    let packed = fs::read(path)?;
    if word(&packed, header.crc_offset) != Some(crc)
        || payload_crc32(&packed, header.crc_offset)? != crc
    {
        return Err("runtime CRC did not survive packing".into());
    }
    Ok(crc)
}

/// Store the payload CRC in the stage-two runtime image `bytes` and return
/// it; a refusal leaves `bytes` as they were.
fn pack(header: &StageTwo, bytes: &mut [u8]) -> Result<u32> {
    // Every field must lie in the header: a profile that puts one outside
    // it is a contract error, never an index out of bounds.
    for (field, offset) in [
        ("magic", header.magic_offset),
        ("ABI version", header.abi_version_offset),
        ("header size", header.header_size_offset),
        ("payload CRC", header.crc_offset),
    ] {
        if offset
            .checked_add(4)
            .is_none_or(|end| end > header.header_bytes)
        {
            return Err(format!(
                "the stage-two contract puts its {field} field at {offset:#x}, outside its \
                 {}-byte header",
                header.header_bytes
            )
            .into());
        }
    }
    if bytes.len() < header.header_bytes as usize {
        return Err("runtime image is shorter than its header".into());
    }
    if word(bytes, header.magic_offset) != Some(header.magic) {
        return Err("runtime image has the wrong stage-two magic".into());
    }
    if word(bytes, header.abi_version_offset) != Some(header.abi_version)
        || word(bytes, header.header_size_offset) != Some(header.header_bytes)
    {
        return Err("runtime image has an incompatible stage-two header".into());
    }
    let crc = payload_crc32(bytes, header.crc_offset)?;
    let at = header.crc_offset as usize;
    bytes
        .get_mut(at..at + 4)
        .ok_or("the runtime image ends inside its CRC field")?
        .copy_from_slice(&crc.to_le_bytes());
    Ok(crc)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stage-two contract shaped like a staged chip's profile.
    fn contract() -> StageTwo {
        StageTwo {
            magic: 0x3247_5453,
            abi_version: 1,
            words: oer_build_chip_facts::HeaderWord::ALL.to_vec(),
            header_bytes: 0,
            magic_offset: 0,
            abi_version_offset: 0,
            header_size_offset: 0,
            crc_offset: 0,
        }
        .derived(oer_build_chip_facts::Widths::WORD_BYTES)
        .unwrap()
    }

    fn put(image: &mut [u8], offset: u32, word: u32) {
        let at = offset as usize;
        image[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }

    fn image() -> Vec<u8> {
        let contract = contract();
        let mut image = vec![0x5a; 128];
        image[..contract.header_bytes as usize].fill(0);
        put(&mut image, contract.magic_offset, contract.magic);
        put(
            &mut image,
            contract.abi_version_offset,
            contract.abi_version,
        );
        put(
            &mut image,
            contract.header_size_offset,
            contract.header_bytes,
        );
        image
    }

    #[test]
    fn packing_stores_the_payload_crc_and_is_repeatable() {
        let contract = contract();
        let image = image();
        let mut packed = image.clone();
        let checksum = pack(&contract, &mut packed).unwrap();
        let mut again = packed.clone();
        assert_eq!(checksum, pack(&contract, &mut again).unwrap());
        assert_eq!(again, packed);
        let at = contract.crc_offset as usize;
        assert_eq!(packed[at..at + 4], checksum.to_le_bytes());
        assert_eq!(packed[..at], image[..at]);
        assert_eq!(packed[at + 4..], image[at + 4..]);
        assert_eq!(
            payload_crc32(&packed, contract.crc_offset).unwrap(),
            checksum
        );
    }

    #[test]
    fn malformed_payload_is_rejected_without_rewriting_it() {
        let contract = contract();
        let mut incompatible = image();
        put(
            &mut incompatible,
            contract.abi_version_offset,
            contract.abi_version + 1,
        );
        for image in [vec![], vec![0x5a; 128], incompatible] {
            let mut bytes = image.clone();
            assert!(pack(&contract, &mut bytes).is_err());
            assert_eq!(bytes, image);
        }
    }

    #[test]
    fn a_field_outside_the_header_is_a_contract_error_not_a_panic() {
        let mut bytes = image();
        for broken in [
            StageTwo {
                crc_offset: 46,
                ..contract()
            },
            StageTwo {
                crc_offset: u32::MAX,
                ..contract()
            },
            StageTwo {
                magic_offset: 1 << 20,
                ..contract()
            },
        ] {
            let error = pack(&broken, &mut bytes).unwrap_err().to_string();
            assert!(error.contains("outside"), "{error}");
        }
        assert_eq!(bytes, image());
    }

    /// The fixture line `key` of the stage-two packing fixture the
    /// bootstrap's contract (`oer-soc-espressif-family-contracts-layout`) checks too.
    fn fixture(key: &str) -> String {
        include_str!("../../../../../soc/espressif/family/contracts/layout/fixtures/stage-two.txt")
            .lines()
            .find_map(|line| Some(line.strip_prefix(key)?.strip_prefix(' ')?.to_owned()))
            .unwrap()
    }

    #[test]
    fn every_staged_chip_packs_the_shared_fixture_as_the_bootstrap_checks_it() {
        let unpacked = fixture("unpacked")
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        let crc = u32::from_str_radix(&fixture("crc32"), 16).unwrap();
        let staged = oer_build_chip_facts::tracked::ids()
            .into_iter()
            .map(|id| oer_build_chip_profile::Profile::tracked(id).unwrap())
            .filter_map(|profile| profile.facts.staged)
            .collect::<Vec<_>>();
        assert!(!staged.is_empty());
        for staged in staged {
            let mut packed = unpacked.clone();
            assert_eq!(pack(&staged.stage_two, &mut packed).unwrap(), crc);
            let at = staged.stage_two.crc_offset as usize;
            assert_eq!(packed[at..at + 4], crc.to_le_bytes());
        }
    }
}
