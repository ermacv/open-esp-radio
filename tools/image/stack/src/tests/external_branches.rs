use super::*;

fn branch(delta: i32, condition: u32) -> u32 {
    let n = delta as u32;
    ((n >> 12 & 1) << 31)
        | ((n >> 5 & 63) << 25)
        | (condition << 12)
        | ((n >> 1 & 15) << 8)
        | ((n >> 11 & 1) << 7)
        | 0x63
}

#[test]
fn an_external_conditional_branch_cannot_hide_the_destinations_frame() {
    // All six RV32 branch conditions use the same accounting as jal x0.
    let transfers = [0, 1, 4, 5, 6, 7]
        .map(|condition| branch(8, condition))
        .into_iter()
        .chain([call(TEXT + 4, TEXT + 12) & !(31 << 7)]);
    for transfer in transfers {
        let image = executable(&[
            Symbol {
                name: "root",
                words: vec![SP_DOWN_16, transfer, RET],
                frame: None,
            },
            leaf(None),
        ]);
        let analysis = analyze(&image, &[], &[]).unwrap();
        let bound = analysis.bound(at(TEXT)).unwrap();
        assert_eq!(
            bound.bytes,
            Some(Offset::new(48)),
            "{transfer:#x}: must not report 16"
        );
        assert_eq!(
            bound.path,
            [
                (at(TEXT), Offset::new(16)),
                (at(TEXT + 12), Offset::new(32))
            ]
        );
        assert!(bound.unresolved.is_empty());
        assert_eq!(
            analysis.functions[&at(TEXT)].transfers[0].kind,
            TransferKind::Tail
        );
    }
}

#[test]
fn an_external_conditional_branch_can_reach_an_earlier_function() {
    let image = executable(&[
        leaf(None),
        Symbol {
            name: "root",
            words: vec![SP_DOWN_16, branch(-16, 0), RET],
            frame: None,
        },
    ]);
    let analysis = analyze(&image, &[], &[]).unwrap();
    let bound = analysis.bound(at(TEXT + 12)).unwrap();
    assert_eq!(bound.bytes, Some(Offset::new(48)));
    assert_eq!(
        bound.path,
        [
            (at(TEXT + 12), Offset::new(16)),
            (at(TEXT), Offset::new(32))
        ]
    );
}

#[test]
fn an_external_conditional_branch_does_not_hide_an_invalid_or_unframed_target() {
    for (delta, destination, reason) in [
        (12, leaf(None), Reason::IntoFunction),
        (0x100, leaf(None), Reason::OutsideImage),
        (
            8,
            Symbol {
                name: "dynamic",
                words: vec![0x0005_0113 /* mv sp, a0 */, RET],
                frame: None,
            },
            Reason::Unframed,
        ),
    ] {
        let image = executable(&[
            Symbol {
                name: "root",
                words: vec![SP_DOWN_16, branch(delta, 0), RET],
                frame: None,
            },
            destination,
        ]);
        let analysis = analyze(&image, &[], &[]).unwrap();
        let bound = analysis.bound(at(TEXT)).unwrap();
        assert_eq!(bound.bytes, None, "{reason:?}");
        assert!(bound.reasons().contains_key(&reason), "{reason:?}");
    }
}

#[test]
fn a_transfer_to_code_in_no_function_is_told_from_one_into_a_function_s_middle() {
    // `root`, `leaf` (12 bytes at TEXT + 12) and a `ret` at TEXT + 24
    // whose symbol is made a local label without a size: code in no
    // function.
    let image = |delta| {
        let mut elf = executable(&[
            Symbol {
                name: "root",
                words: vec![SP_DOWN_16, branch(delta, 0), RET],
                frame: None,
            },
            leaf(None),
            Symbol {
                name: "label",
                words: vec![RET],
                frame: None,
            },
        ]);
        let mut entry = (TEXT + 24).to_le_bytes().to_vec();
        entry.extend_from_slice(&4u32.to_le_bytes());
        entry.push(0x12);
        let at = elf
            .windows(entry.len())
            .position(|window| window == entry)
            .expect("the label's symbol entry");
        // STB_LOCAL, STT_NOTYPE, no size.
        elf[at + 4..at + 8].copy_from_slice(&0u32.to_le_bytes());
        elf[at + 8] = 0x00;
        elf
    };
    for (delta, reason) in [
        // TEXT + 16: inside `leaf`, past its entry.
        (12, Reason::IntoFunction),
        // TEXT + 24: the label, after `leaf` ends.
        (20, Reason::OutsideFunctions),
    ] {
        let analysis = analyze(&image(delta), &[], &[]).unwrap();
        let bound = analysis.bound(at(TEXT)).unwrap();
        assert_eq!(bound.bytes, None, "{reason:?}");
        assert_eq!(bound.reasons(), BTreeMap::from([(reason, 1)]), "{reason:?}");
        assert_ne!(
            Reason::IntoFunction.to_string(),
            Reason::OutsideFunctions.to_string()
        );
    }
}
