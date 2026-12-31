//! A hart's PMA chain ([`Pma`]) rendered as the straight-line assembly
//! its entry runs: the bootstrap's on the boot hart, the generated entry on
//! each secondary hart.

use alloc::{format, string::String, vec::Vec};

use oer_build_chip_facts::{Pma, Result};

/// The assembly macro `PMA_PROGRAM`: every write of [`Pma::writes`], in its
/// order. None is read back: no entry has a lock, and [`Pma::of`] refuses a
/// bound that an address CSR does not keep. It touches `t0` alone, no memory
/// and no stack.
pub fn assembly(pma: &Pma) -> String {
    let mut text = String::from(
        "    // Generated from the chip's `[pma-chain] ranges` and the family's `[pma]`.\n    .macro PMA_PROGRAM\n",
    );
    for write in pma.writes() {
        add_line!(
            text,
            "    li t0, {value:#010x}\n    csrw {csr:#x}, t0",
            value = write.value,
            csr = write.csr,
        );
    }
    text.push_str("    .endm\n");
    text
}

/// `PMA_PROGRAM` of a build that names no chip: assembling it fails, so no
/// entry is built without its chip's chain.
pub const WITHOUT_CHIP: &str =
    "    .macro PMA_PROGRAM\n    .error \"the PMA chain needs the chip's facts\"\n    .endm\n";

/// `PMA_PROGRAM` for the chip a build names, `chip` (the platform port's
/// chip id), with the facts' files it was read from, for the recipe to
/// track; a build that names no chip gets [`WITHOUT_CHIP`] and no file.
///
/// # Errors
///
/// The chip's facts do not load or state no PMA chain.
pub fn tracked(chip: Option<&str>) -> Result<(String, Vec<String>)> {
    let Some(id) = chip else {
        return Ok((WITHOUT_CHIP.into(), Vec::new()));
    };
    let (facts, files) = oer_build_chip_facts::tracked::facts(id)?;
    Ok((assembly(&Pma::of(&facts)?), files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_chain_s_writes_in_their_order_and_nothing_else() {
        let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").expect("S31 facts");
        let pma = Pma::of(&facts).expect("S31 PMA chain");
        let assembly = assembly(&pma);
        let program = assembly
            .split_once(".macro PMA_PROGRAM\n")
            .and_then(|(_, rest)| rest.split_once("    .endm"))
            .expect("the macro")
            .0;
        let expected = pma
            .writes()
            .iter()
            .map(|write| {
                format!(
                    "    li t0, {:#010x}\n    csrw {:#x}, t0\n",
                    write.value, write.csr
                )
            })
            .collect::<String>();
        assert_eq!(program, expected);
    }

    #[test]
    fn a_build_without_a_chip_has_a_program_that_does_not_assemble() {
        assert!(WITHOUT_CHIP.contains(".macro PMA_PROGRAM\n"));
        assert!(WITHOUT_CHIP.contains(".error"));
        assert!(!WITHOUT_CHIP.contains("csrw"));
    }

    #[test]
    fn a_build_without_a_chip_gets_the_program_that_does_not_assemble_and_tracks_nothing() {
        let (program, files) = tracked(None).expect("no chip, no facts to load");
        assert_eq!(program, WITHOUT_CHIP);
        assert!(files.is_empty());
    }

    #[test]
    fn a_build_with_its_chip_gets_the_chip_s_program_and_the_facts_it_read() {
        let (program, files) = tracked(Some("esp32s31")).expect("S31 facts");
        let (facts, read) = oer_build_chip_facts::tracked::facts("esp32s31").expect("S31 facts");
        assert_eq!(program, assembly(&Pma::of(&facts).expect("the S31 chain")));
        assert_eq!(files, read);
        assert!(tracked(Some("no-such-chip")).is_err());
    }
}
