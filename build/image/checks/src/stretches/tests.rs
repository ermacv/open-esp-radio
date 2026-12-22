use oer_build_image_stack::stretch::Stretch;
use oer_portable_values_address_space::Address;

use std::collections::BTreeSet;

use super::unmasking_callees;

#[test]
fn a_callee_of_the_path_that_may_unmask_is_named() {
    let mut stretch = Stretch {
        instructions: 40,
        ..Stretch::default()
    };
    stretch.functions.insert(Address::new(0x100), (10, 1));
    stretch.functions.insert(Address::new(0x200), (20, 1));
    stretch.functions.insert(Address::new(0x300), (10, 1));
    // The start masks and unmasks itself: not a callee.
    let unmasking = BTreeSet::from([0x100, 0x300].map(Address::new));
    assert_eq!(
        unmasking_callees(&stretch, Address::new(0x100), &unmasking),
        [Address::new(0x300)]
    );
    assert!(
        unmasking_callees(
            &stretch,
            Address::new(0x100),
            &BTreeSet::from([Address::new(0x100)])
        )
        .is_empty()
    );
}

#[test]
fn a_mask_whose_path_calls_an_unmasking_function_names_it_in_place_of_a_length() {
    use crate::stack::tests::{
        Code, LOAD_RA, RET, SAVE_RA, SP_DOWN_16, SP_UP_16, TEXT, call, image,
    };
    // `csrrci`/`csrrsi zero, mstatus, 8`.
    const MASK: u32 = (0x300 << 20) | (8 << 15) | (7 << 12) | 0x73;
    const UNMASK: u32 = (0x300 << 20) | (8 << 15) | (6 << 12) | 0x73;
    const UNMASKING: u32 = TEXT + 28;
    let image = image(
        &[
            Code {
                name: "masking",
                words: vec![
                    SP_DOWN_16,
                    SAVE_RA,
                    MASK,
                    call(TEXT + 12, UNMASKING),
                    LOAD_RA,
                    SP_UP_16,
                    RET,
                ],
                frame: Some(16),
            },
            Code {
                name: "unmasking",
                words: vec![UNMASK, RET],
                frame: Some(0),
            },
        ],
        &[],
    );
    let sites = crate::interrupt_masks::sites(&image).unwrap();
    let report = super::part(&image, &[], &sites).render();
    assert!(
        report.contains(
            "0x00001008 csrrci zero, 0x300, 8 in masking: unmasked in a callee, not followed: \
             unmasking\n"
        ),
        "{report}"
    );
    assert!(!report.contains("in masking: at least"), "{report}");
}
