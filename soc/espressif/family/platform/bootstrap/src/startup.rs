//! What the entry says of its PMA program, by the registers it passes `bootstrap_main`.

/// The kind the entry passes `bootstrap_main` when a PMA write did not read
/// back; zero is the chain programmed.
pub const PMA_FAILED: u32 = 1;

/// The entry's PMA outcome from the registers it passes `bootstrap_main`:
/// `kind` zero, or [`PMA_FAILED`] with the write's reported `index`, the
/// value `written` and the value `read`.
pub const fn pma_outcome(
    kind: u32,
    index: u32,
    written: u32,
    read: u32,
) -> Result<(), oer_soc_espressif_family_boot::PmaReadback> {
    match kind {
        0 => Ok(()),
        _ => Err(oer_soc_espressif_family_boot::PmaReadback {
            index,
            written,
            read,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_s_pma_outcome_is_the_chain_or_the_failed_write() {
        assert_eq!(pma_outcome(0, 7, 8, 9), Ok(()));
        assert_eq!(
            pma_outcome(PMA_FAILED, 0x103, 0x0b80_0000, 0),
            Err(oer_soc_espressif_family_boot::PmaReadback {
                index: 0x103,
                written: 0x0b80_0000,
                read: 0,
            })
        );
    }
}
