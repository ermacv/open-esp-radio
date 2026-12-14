use super::*;

/// A scan by the decoder's whole set, as these tests' code needs.
fn scan_set(address: u32, code: &[u8]) -> Vec<Site> {
    scan(Address::new(address), code, crate::every_decoded())
}

/// Little-endian words of 32-bit instructions.
fn code(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// `csrrci x0, mstatus, 8`: clears MIE.
const CLEAR_MIE: u32 = 0x3004_7073;
/// `csrrw x0, mintthresh, a0`: writes the threshold.
const WRITE_THRESHOLD: u32 = 0x3475_1073;
/// `csrrs a0, mstatus, x0`: reads only.
const READ_MSTATUS: u32 = 0x3000_2573;
/// `csrrs a0, mintthresh, x0`: reads only.
const READ_THRESHOLD: u32 = 0x3470_2573;
/// `csrrci x0, mstatus, 2`: clears SIE, not MIE.
const CLEAR_SIE: u32 = 0x3001_7073;
/// `csrrc x0, mstatus, t1`: clears the bits `t1` names, as a trap entry does.
const CLEAR_BY_REGISTER: u32 = 0x3003_3073;
/// `csrrc a0, mstatus, x0`: reads only.
const CLEAR_BY_ZERO: u32 = 0x3000_3573;
/// `csrrw x0, mstatus, t0`: writes `mstatus` whole.
const WRITE_MSTATUS: u32 = 0x3002_9073;
/// `addi x0, x0, 0`.
const NOP: u32 = 0x0000_0013;

#[test]
fn a_fixture_that_masks_in_two_functions_is_reported_by_function_and_address() {
    // Two functions: one clears MIE, clears bits by a register and writes
    // mstatus whole, one writes the threshold; each also reads its CSR, which
    // is no mask.
    let first = scan_set(
        0x4000_0000,
        &code(&[
            NOP,
            READ_MSTATUS,
            CLEAR_MIE,
            CLEAR_SIE,
            CLEAR_BY_REGISTER,
            CLEAR_BY_ZERO,
            WRITE_MSTATUS,
        ]),
    );
    let second = scan_set(0x4000_0100, &code(&[READ_THRESHOLD, WRITE_THRESHOLD]));
    assert_eq!(
        first
            .iter()
            .map(|site| (site.address.get(), site.mask()))
            .collect::<Vec<_>>(),
        [
            (0x4000_0008, Some(Mask::ClearsMie)),
            (0x4000_0010, Some(Mask::ClearsMstatusBits)),
            (0x4000_0018, Some(Mask::WritesMstatus))
        ]
    );
    assert_eq!(
        second
            .iter()
            .map(|site| (site.address.get(), site.mask()))
            .collect::<Vec<_>>(),
        [(0x4000_0104, Some(Mask::WritesThreshold))]
    );
    let rows: Vec<_> = first
        .into_iter()
        .map(|site| (site, "masks".to_owned()))
        .chain(
            second
                .into_iter()
                .map(|site| (site, "thresholds".to_owned())),
        )
        .collect();
    let report = part(&rows).render();
    assert!(report.contains("0x40000008\t"), "{report}");
    assert!(report.contains("clears mstatus.MIE\tmasks"), "{report}");
    assert!(
        report.contains("clears mstatus bits by a register\tmasks"),
        "{report}"
    );
    assert!(report.contains("writes mstatus\tmasks"), "{report}");
    assert!(
        report.contains("writes the threshold\tthresholds"),
        "{report}"
    );
    assert_eq!(report.lines().count(), 6, "{report}");
}

#[test]
fn an_image_without_a_mask_says_so() {
    assert!(scan_set(0, &code(&[NOP, READ_MSTATUS, READ_THRESHOLD])).is_empty());
    assert!(part(&[]).render().ends_with("none\n"));
}

/// A 32-bit parcel the decoder refuses (custom-0, opcode `0001011`) whose
/// upper half ends in `11`: read on its own, that half begins a 32-bit
/// `lb` that swallows the low half of the next instruction.
const REFUSED_WORD: u32 = 0x0003_000b;

#[test]
fn a_mask_write_after_a_refused_word_is_reported() {
    let code = code(&[REFUSED_WORD, CLEAR_MIE]);
    assert_eq!(
        oer_tools_analysis_riscv_decode::decode(&code, crate::every_decoded()).ok(),
        None,
        "the fixture's first word is one the decoder refuses"
    );
    let sites = scan_set(0x4000_0000, &code);
    assert_eq!(
        sites
            .iter()
            .map(|site| (site.address.get(), site.mask()))
            .collect::<Vec<_>>(),
        [(0x4000_0004, Some(Mask::ClearsMie))]
    );
}

#[test]
fn a_parcel_longer_than_32_bits_ends_the_scan_with_a_row_of_its_own() {
    // A 48-bit first parcel (`011111`), a halfword of it, then a mask write
    // the scan cannot place.
    let mut bytes = vec![0x1f, 0x00, 0x00, 0x00];
    bytes.extend(code(&[CLEAR_MIE]));
    let sites = scan_set(
        0x4000_0000,
        &code(&[CLEAR_MIE])
            .into_iter()
            .chain(bytes)
            .collect::<Vec<_>>(),
    );
    assert_eq!(
        sites
            .iter()
            .map(|site| (site.address.get(), site.mask()))
            .collect::<Vec<_>>(),
        [(0x4000_0000, Some(Mask::ClearsMie)), (0x4000_0004, None)]
    );
    let report = part(&[(sites.into_iter().nth(1).unwrap(), "long".to_owned())]).render();
    assert!(
        report.contains(
            "0x40000004\tlonger than 32 bits\tunknown: the rest of the function is not read\tlong\n"
        ),
        "{report}"
    );
}

#[test]
fn a_decoded_instruction_is_stepped_whole_and_no_row_comes_from_inside_it() {
    // `addi x0, x6, 0x707` (a hint), whose upper half is the low half of
    // `csrrci x0, mstatus, 8`; then the halfword 0x3004, which completes that
    // write when read from inside the `addi`, and `c.nop`.
    const ADDI_HIDING_HALF_A_MASK: u32 = 0x7073_0013;
    let mut bytes = code(&[ADDI_HIDING_HALF_A_MASK]);
    bytes.extend([0x04, 0x30, 0x01, 0x00]);
    assert_eq!(
        oer_tools_analysis_riscv_decode::decode(&bytes, crate::every_decoded())
            .ok()
            .map(|decoded| decoded.length().bytes()),
        Some(4),
        "the fixture's first word decodes as one 32-bit instruction"
    );
    let inside = oer_tools_analysis_riscv_decode::decode(&bytes[2..], crate::every_decoded())
        .ok()
        .map(|decoded| mask_of(&decoded.instruction()));
    assert_eq!(
        inside,
        Some(Some(Mask::ClearsMie)),
        "read from inside, a mask write"
    );
    assert!(scan_set(0x4000_0000, &bytes).is_empty());
}
