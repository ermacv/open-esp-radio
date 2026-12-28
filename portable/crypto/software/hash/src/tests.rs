use super::*;

/// FIPS 180-4's example of one block, `abc`, by both, and by either again behind another run.
#[test]
fn a_block_hashes_as_the_standard_s_example() {
    let mut block = [0; 16];
    block[0] = u32::from_le_bytes([b'a', b'b', b'c', 0x80]);
    block[15] = u32::from_le_bytes([0, 0, 0, 24]);
    let digest = |words: &[u32]| -> [u32; 2] { [words[0].swap_bytes(), words[1].swap_bytes()] };
    for _ in 0..2 {
        let mut state = [0; 5];
        let Ok(()) = HashEngine::<Sha1>::with_run(&mut SoftwareHash, |run| {
            HashRun::<Sha1>::write(run, &block);
            let Ok(()) = HashRun::<Sha1>::compress(run, Origin::Initial, &mut state);
        });
        assert_eq!(digest(&state), [0xa999_3e36, 0x4706_816a]);
        let mut state = [0; 8];
        let Ok(()) = HashEngine::<Sha256>::with_run(&mut SoftwareHash, |run| {
            HashRun::<Sha256>::write(run, &block);
            let Ok(()) = HashRun::<Sha256>::compress(run, Origin::Initial, &mut state);
        });
        assert_eq!(digest(&state), [0xba78_16bf, 0x8f01_cfea]);
    }
}

#[test]
fn a_given_state_and_the_one_in_place_are_one_origin() {
    let Ok(()) = HashEngine::<Sha256>::with_run(&mut SoftwareHash, |run| {
        let given = [7, 6, 5, 4, 3, 2, 1, 0];
        let mut placed = given;
        let mut state = [0; 8];
        HashRun::<Sha256>::write(run, &[1, 2, 3]);
        let Ok(()) = HashRun::<Sha256>::compress(run, Origin::Given(&given), &mut state);
        let Ok(()) = HashRun::<Sha256>::compress(run, Origin::InPlace, &mut placed);
        assert_eq!(state, placed);
        // The words behind the first stay.
        HashRun::<Sha256>::write(run, &[9]);
        assert_eq!(run.0[..4], [9, 2, 3, 0]);
    });
}

#[test]
fn a_run_s_block_is_erased_on_drop() {
    fn erased<T: ZeroizeOnDrop>() {}
    erased::<SoftwareRun>();
    let mut run = SoftwareRun([!0; 16]);
    run.zeroize();
    assert_eq!(run.0, [0; 16]);
}
