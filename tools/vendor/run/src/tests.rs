use super::*;
use clap::CommandFactory as _;

#[test]
fn every_comparison_is_each_subcommand_with_its_defaults() {
    let every = Comparison::every().expect("each subcommand parses alone");
    let names: Vec<&str> = every.iter().map(Comparison::name).collect();
    let subcommands: Vec<String> = Cli::command()
        .get_subcommands()
        .map(|subcommand| subcommand.get_name().to_owned())
        .filter(|name| !matches!(name.as_str(), "all" | "pins" | "pair" | "help"))
        .collect();
    assert_eq!(names, subcommands);
    assert!(every.iter().any(|comparison| matches!(
        comparison,
        Comparison::Registration {
            detector: registration::Detector::Near
        }
    )));
}
