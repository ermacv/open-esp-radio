//! A hart's PMA chain ([`Pma`]) rendered as the straight-line assembly
//! its entry runs: the bootstrap's on the boot hart, the generated entry on
//! each secondary hart.

use alloc::{format, string::String, vec::Vec};

use oer_build_chip_facts::{Pma, Result};

/// The assembly macro `PMA_PROGRAM fail kind`: every write of
/// [`Pma::writes`], each read back. A mismatch branches to `fail` with
/// `a0` = `kind`, `a1` = the write's index, `t0` = the value written and
/// `t1` = the value read; it touches no memory and no stack.
pub fn assembly(pma: &Pma) -> String {
    let mut text = String::from(
        "    // Generated from the chip's `[pma-chain] ranges` and the family's `[pma]`.\n    .macro PMA_PROGRAM fail, kind\n    li a0, \\kind\n",
    );
    for write in pma.writes() {
        add_line!(
            text,
            "    li a1, {index:#x}\n    li t0, {value:#010x}\n    csrw {csr:#x}, t0\n    csrr t1, {csr:#x}\n    bne t1, t0, \\fail",
            index = write.index,
            value = write.value,
            csr = write.csr,
        );
    }
    text.push_str("    .endm\n");
    text
}

/// `PMA_PROGRAM` of a build that names no chip: assembling it fails, so no
/// entry is built without its chip's chain.
pub const WITHOUT_CHIP: &str = "    .macro PMA_PROGRAM fail, kind\n    .error \"the PMA chain needs the chip's facts\"\n    .endm\n";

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
    fn every_write_is_read_back_and_compared_after_every_entry_is_disabled() {
        let (facts, _) = oer_build_chip_facts::tracked::facts("esp32s31").expect("S31 facts");
        let pma = Pma::of(&facts).expect("S31 PMA chain");
        let writes = pma.writes();
        // Every write is read back and compared.
        let assembly = assembly(&pma);
        assert_eq!(assembly.matches("csrw ").count(), writes.len());
        assert_eq!(assembly.matches("csrr t1, ").count(), writes.len());
        assert_eq!(assembly.matches("bne t1, t0, \\fail").count(), writes.len());
        let first_address = assembly
            .find(&format!("csrw {:#x},", pma.csrs.addr_csr))
            .expect("an address write");
        let last_disable = assembly
            .rfind(&format!(
                "li t0, {:#010x}\n    csrw {:#x}",
                pma.csrs.disabled,
                pma.csrs.cfg_csr + pma.csrs.entries - 1
            ))
            .expect("the last disable");
        assert!(last_disable < first_address);
    }

    #[test]
    fn a_build_without_a_chip_has_a_program_that_does_not_assemble() {
        assert!(WITHOUT_CHIP.contains(".macro PMA_PROGRAM fail, kind"));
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
