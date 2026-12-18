//! A secondary hart's PMA chain ([`Pma`]) rendered as the straight-line
//! assembly its generated entry runs.

use alloc::{format, string::String};

use oer_chips_family_facts::Pma;

/// The assembly macro `PMA_PROGRAM fail kind`: every write of
/// [`Pma::writes`], each read back. A mismatch branches to `fail` with
/// `a0` = `kind`, `a1` = the write's index, `t0` = the value written and
/// `t1` = the value read; it touches no memory and no stack.
pub fn assembly(pma: &Pma) -> String {
    let mut text = String::from(
        "    // Generated from the chip's `[hart-entry] pma` and the family's `[pma]`.\n    .macro PMA_PROGRAM fail, kind\n    li a0, \\kind\n",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_write_is_read_back_and_compared_after_every_entry_is_disabled() {
        let (facts, _) = oer_chips_family_facts::tracked::facts("esp32s31").expect("S31 facts");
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
}
