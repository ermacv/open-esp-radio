use super::{cuts, search};
use crate::Counted;
use crate::synthetic::Bowl;

#[test]
fn the_cuts_lie_inside_and_apart() {
    for (low, high) in [(0, 120), (196, 316), (10, 14), (10, 13)] {
        let (left, right) = cuts(low, high);
        assert!(
            low <= left && left < right && right <= high,
            "{low}..{high}"
        );
    }
}

#[test]
fn on_a_bowl_the_search_lands_on_its_least_word_in_a_few_points() {
    for least in [[256, 256], [250, 270], [210, 300]] {
        let mut bowl = Bowl::exact(least, 4);
        let mut counted = Counted::new(&mut bowl);
        let found = search(&mut counted, [256, 256], 60);
        assert_eq!(found, least);
        // About log(121) / log(phi) cuts and the last few codes, each
        // component.
        assert!(counted.measurements <= 2 * 16, "{}", counted.measurements);
    }
}
