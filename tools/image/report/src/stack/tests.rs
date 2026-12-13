use super::*;

fn step(function: &str, frame: u64, entry: u64) -> StepRecord {
    StepRecord {
        function: function.to_owned(),
        address: 0,
        frame,
        entry,
        recursion: false,
    }
}

#[test]
fn the_profiles_name_each_step_cost_next_chain_and_share() {
    let profiles = Profiles {
        near_percent: 10,
        roots: vec![
            RootProfile::Read {
                label: "CPU0 task stack".to_owned(),
                bound: 80,
                proven: true,
                installed: 0,
                worst: ChainRecord {
                    depth: 80,
                    steps: vec![
                        step("root", 16, 0),
                        step("big", 32, 16),
                        step("leaf", 32, 48),
                    ],
                },
                costs: vec![Cost {
                    function: "leaf".to_owned(),
                    address: 0,
                    frame: 32,
                    cost: 32,
                }],
                next: vec![
                    NextRecord {
                        avoided: "big".to_owned(),
                        unavoidable: vec!["main".to_owned()],
                        chain: Some(ChainRecord {
                            depth: 64,
                            steps: vec![step("root", 16, 0)],
                        }),
                    },
                    NextRecord {
                        avoided: "root".to_owned(),
                        unavoidable: vec![],
                        chain: None,
                    },
                ],
                shares: vec![ShareRecord {
                    percent: 90,
                    chains: 1 << 40,
                    at_least: true,
                }],
            },
            RootProfile::Differs {
                label: "T0".to_owned(),
                bound: 96,
                found: 80,
            },
        ],
    };
    let text = profiles.render();
    for line in [
        "\nCPU0 task stack: 80 bytes, proven\n",
        "\n         32      48      80 leaf\n",
        "\n         32      32 leaf\n",
        "chains within 10 % of the bound:\n",
        "\n  every chain passes main\n",
        "\n  second chain, avoiding big: 64 bytes\n",
        "\n  third chain: none avoids the frames above\n",
        "\n     90 %  at least 1099511627776\n",
        "\nT0: the profile's worst chain reaches 80 bytes, the bound 96: no profile\n",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
    let json = serde_json::to_value(&profiles.roots[0]).unwrap();
    assert_eq!(json["kind"], "read");
    assert_eq!(json["worst"]["steps"][2]["entry"], 48);
}
