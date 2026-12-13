use super::*;
use std::cell::Cell;

#[test]
fn each_lap_is_the_time_since_the_one_before() {
    let now = Cell::new(Duration::from_millis(5));
    let clock = || now.get();
    let mut laps = Laps::start(&clock);
    now.set(Duration::from_millis(12));
    laps.lap("analysis");
    // A step measured elsewhere stands for the time since the last lap.
    now.set(Duration::from_millis(15));
    laps.extend([Step {
        name: "link".into(),
        took: Duration::from_millis(100),
    }]);
    now.set(Duration::from_millis(23));
    laps.lap(String::from("frames"));
    assert_eq!(
        laps.steps(),
        [
            Step {
                name: "analysis".into(),
                took: Duration::from_millis(7),
            },
            Step {
                name: "link".into(),
                took: Duration::from_millis(100),
            },
            Step {
                name: "frames".into(),
                took: Duration::from_millis(8),
            },
        ]
    );
}

#[test]
fn cargo_s_figure_is_read_from_its_finished_line() {
    let lines = |last: &str| {
        vec![
            "   Compiling x v0.1.0".to_owned(),
            "    Finished `dev` profile [unoptimized] target(s) in 9.00s".to_owned(),
            last.to_owned(),
        ]
    };
    assert_eq!(
        cargo_figure(&lines(
            "    Finished `release` profile [optimized] target(s) in 0.32s"
        )),
        Some(Duration::from_millis(320))
    );
    assert_eq!(
        cargo_figure(&lines(
            "    Finished `firmware` profile [optimized + debuginfo] target(s) in 1m 02s"
        )),
        Some(Duration::from_secs(62))
    );
    // The last Finished line is the build's.
    assert_eq!(
        cargo_figure(&lines("warning: something after")),
        Some(Duration::from_secs(9))
    );
    assert_eq!(cargo_figure(&["error: could not compile".to_owned()]), None);
    assert_eq!(
        cargo_figure(&["    Finished `x` profile target(s) in soon".to_owned()]),
        None
    );
}
