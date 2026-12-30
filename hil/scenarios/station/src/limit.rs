//! How far a receiver goes: the router's power at which it loses one frame in ten, and the rows that find it.

use oer_portable_values_power::Dbm;

/// The router's own power, which is the most that it can be limited to.
const MOST: i16 = 20;

/// How far over the limit and under it the rows of a rate stand, in decibels.
const MARGINS: [i16; 4] = [4, 2, 0, -2];

/// The rates that are asked, each an HE-MCS at 20 MHz and the level at which it loses one frame in ten.
///
/// SOURCE: ESP32-S31 Series Datasheet, pre-release v0.6, table 6-4 (typical: -68.5, -74.5 and -82), whole decibels down.
pub const LIMITS: [(u8, Dbm); 3] = [(9, Dbm::new(-69)), (7, Dbm::new(-75)), (4, Dbm::new(-82))];

/// The powers of the router, in dBm, from the greatest down, by which a frame of the router's own power, `heard` at the
/// board, comes about its `limit`. Those that the router has not are left out.
pub fn powers(limit: Dbm, heard: Dbm) -> Vec<u8> {
    let at_the_limit = MOST
        .saturating_add(limit.get().into())
        .saturating_sub(heard.get().into());
    let margins = MARGINS.map(|margin| at_the_limit.saturating_add(margin));
    margins
        .into_iter()
        .filter(|power| (1..=MOST).contains(power))
        .filter_map(|power| u8::try_from(power).ok())
        .collect()
}

/// What came of a power: the frames that the router sent again of those that `came`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub power: u8,
    pub again: u64,
    pub came: u64,
}

/// One frame of so many is lost at the limit.
const ONE_OF: f64 = 10.0;

/// The router's power at which one frame in ten is lost, between the two powers of `rows` that have it between them, by
/// the logarithm of the loss, which falls about evenly with the level there. The rows of one power count as one. None
/// where the loss does not pass it, or passes it more than once.
pub fn limit(rows: &[Row]) -> Option<f64> {
    let mut powers: Vec<u8> = rows.iter().map(|row| row.power).collect();
    powers.sort_unstable();
    powers.dedup();
    let lost = |power: u8| {
        let of_it = rows.iter().filter(|row| row.power == power);
        let (again, came) = of_it.fold((0_u64, 0_u64), |(again, came), row| {
            (
                again.saturating_add(row.again),
                came.saturating_add(row.came),
            )
        });
        // Half a frame for none, which has no logarithm.
        let again = (again as f64).max(0.5);
        (f64::from(power), (again / (again + came as f64)).log10())
    };
    let wanted = ONE_OF.recip().log10();
    let points: Vec<_> = powers.into_iter().map(lost).collect();
    let mut passes = points.windows(2).filter_map(|two| match two {
        [(weaker, more), (stronger, less)] if *more >= wanted && *less < wanted => {
            Some(stronger - (stronger - weaker) * (wanted - less) / (more - less))
        }
        _ => None,
    });
    let first = passes.next();
    first.filter(|_| passes.next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_stand_about_the_limit_where_the_router_has_the_power() {
        let heard = Dbm::new(-64);
        let [nine, seven, four] = LIMITS.map(|(_, limit)| powers(limit, heard));
        assert_eq!(nine, [19, 17, 15, 13]);
        assert_eq!(seven, [13, 11, 9, 7]);
        // Two decibels under the limit would be the power 0.
        assert_eq!(four, [6, 4, 2]);
        // At the bench no power is weak enough, and behind too much metal none is strong enough.
        assert!(powers(Dbm::new(-69), Dbm::new(-32)).is_empty());
        assert!(powers(Dbm::new(-69), Dbm::new(-94)).is_empty());
    }

    fn row(power: u8, again: u64, came: u64) -> Row {
        Row { power, again, came }
    }

    #[test]
    fn the_limit_lies_between_the_two_powers_by_the_logarithm_of_the_loss() {
        // One frame of a hundred is lost at 12 and every one at 10: a tenth is the middle of the two.
        let rows = [
            row(14, 0, 1_000),
            row(12, 1, 99),
            row(12, 10, 990),
            row(10, 100, 0),
        ];
        let limit = limit(&rows).unwrap();
        assert!((limit - 11.0).abs() < 1e-9, "{limit}");
    }

    #[test]
    fn a_loss_that_never_passes_one_in_ten_or_passes_it_twice_names_no_limit() {
        assert_eq!(limit(&[row(12, 1, 99), row(10, 2, 98)]), None);
        assert_eq!(limit(&[row(12, 50, 50), row(10, 60, 40)]), None);
        let twice = [
            row(16, 1, 99),
            row(14, 30, 70),
            row(12, 1, 99),
            row(10, 30, 70),
        ];
        assert_eq!(limit(&twice), None);
        assert_eq!(limit(&[]), None);
    }
}
