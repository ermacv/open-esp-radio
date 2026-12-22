use oer_portable_values_address_space::{Address, Image};

/// [`super::head`] over the tests' words, each an address.
fn head(edges: &[(u32, u32)], entry: u32, address: u32) -> Option<u32> {
    let edges: Vec<(Address<Image>, Address<Image>)> = edges
        .iter()
        .map(|&(from, to)| (Address::new(from), Address::new(to)))
        .collect();
    super::head(&edges, Address::new(entry), Address::new(address)).map(Address::get)
}

/// Straight code from `0` to `n` by fall-through, in steps of 4.
fn straight(n: u32) -> Vec<(u32, u32)> {
    (0..n).step_by(4).map(|at| (at, at + 4)).collect()
}

#[test]
fn straight_code_lies_in_no_loop() {
    let edges = straight(16);
    for address in [0, 4, 8, 12, 16] {
        assert_eq!(head(&edges, 0, address), None, "{address}");
    }
}

#[test]
fn a_body_lies_in_the_loop_its_back_edge_closes() {
    // 4 .. 12 is the loop: 12 branches back to 4 or falls to 16.
    let mut edges = straight(16);
    edges.push((12, 4));
    for address in [4, 8, 12] {
        assert_eq!(head(&edges, 0, address), Some(4), "{address}");
    }
    assert_eq!(head(&edges, 0, 0), None);
    assert_eq!(head(&edges, 0, 16), None);
}

#[test]
fn the_innermost_of_two_nested_loops_is_named() {
    // Outer 4 .. 20 (20 -> 4), inner 8 .. 12 (12 -> 8).
    let mut edges = straight(24);
    edges.extend([(20, 4), (12, 8)]);
    assert_eq!(head(&edges, 0, 8), Some(8));
    assert_eq!(head(&edges, 0, 12), Some(8));
    assert_eq!(head(&edges, 0, 16), Some(4));
    assert_eq!(head(&edges, 0, 4), Some(4));
}

#[test]
fn an_instruction_that_branches_to_itself_is_its_own_loop() {
    let mut edges = straight(8);
    edges.push((4, 4));
    assert_eq!(head(&edges, 0, 4), Some(4));
    assert_eq!(head(&edges, 0, 8), None);
}

#[test]
fn a_loop_through_the_entry_is_headed_there() {
    // The function's first instruction is the loop's: 8 jumps back to 0.
    let mut edges = straight(12);
    edges.push((8, 0));
    assert_eq!(head(&edges, 0, 4), Some(0));
}

#[test]
fn a_loop_with_two_ways_in_is_headed_at_its_lowest_entrance() {
    // 0 branches to 8 or falls to 4; 4 .. 12 loops (12 -> 4).
    let mut edges = straight(16);
    edges.extend([(0, 8), (12, 4)]);
    assert_eq!(head(&edges, 0, 12), Some(4));
}
