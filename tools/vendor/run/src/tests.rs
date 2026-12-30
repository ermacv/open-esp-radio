use super::*;
use clap::CommandFactory as _;

/// The table has every subcommand's comparison in each daily world, the channel at each tuning, and each row a name of
/// its own.
#[test]
fn the_table_has_every_comparison_in_every_daily_world() {
    let cases = Case::daily().expect("each subcommand parses alone");
    let mut names: Vec<String> = cases.iter().map(Case::name).collect();
    for subcommand in Cli::command().get_subcommands() {
        let name = subcommand.get_name();
        if matches!(name, "all" | "pins" | "pair" | "help" | "pbus-clear") {
            continue;
        }
        for world in ["still", "moving"] {
            for start in ["zeros", "ones"] {
                let row = format!("{name}-{world}-{start}");
                assert!(names.contains(&row), "{row}");
            }
        }
    }
    for name in [
        "pbus-clear",
        "channel-above-moving-ones",
        "channel-below-still-zeros",
        "channel-14-option-moving-ones",
    ] {
        assert!(names.iter().any(|one| one == name), "{name}");
    }
    let all = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all);
}

/// A world is a comparison's alone, and of one whose devices measure.
#[test]
fn a_command_without_measurements_takes_no_world() {
    for command in ["all", "pins", "pbus-clear", "pair"] {
        for (option, value) in [("--world", "still"), ("--from", "ones")] {
            let cli = Cli::try_parse_from(["vendor-run", option, value, command])
                .expect("the words are known");
            assert_eq!(run(&cli), Err(NO_WORLD.to_owned()), "{command} {option}");
        }
    }
}
