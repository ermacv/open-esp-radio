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

/// Parts of a record, held in the test's source.
fn parts() -> Vec<crate::Part> {
    serde_json::from_str(include_str!("parts.json")).unwrap()
}

#[test]
fn each_part_prints_its_report_from_the_record_alone() {
    let parts = parts();
    let files: Vec<_> = parts.iter().map(crate::Part::file).collect();
    assert_eq!(
        files,
        [
            "runtime-frames.txt",
            "bootstrap-frames.txt",
            "runtime-reachability.txt",
            "bootstrap-stack.txt"
        ]
    );
    let texts: Vec<_> = parts.iter().map(crate::Part::render).collect();
    assert_eq!(
        texts[0],
        "Function frames (bytes): limit 4096, recorded 12, of at least 1024 3, above limit 2\n\
         frame\tstatus\tfunction\n\
         6528\tover limit\tapp::big\n\
         5000\texception\tapp::excepted\n\
         1024\twithin limit\tapp::middle\n\
         \n\
         Frame exceptions (bytes)\n\
         frame\tceiling\tspare\tfunction\treason\n\
         5000\t4800\t-200\tapp::excepted\ta buffer\n\
         warning: frame `app::big` is 6528 bytes, above the 4096-byte move limit\n\
         warning: frame `app::excepted` is 5000 bytes, above its exception ceiling of 4800 bytes\n"
    );
    assert_eq!(
        texts[1],
        "Function frames (bytes): limit 4096, recorded 3, of at least 1024 0, above limit 0\n\
         frame\tstatus\tfunction\n\
         \n\
         Frame exceptions (bytes)\n\
         frame\tceiling\tspare\tfunction\treason\n\
         error: frame exception `gone` matches 0 functions (expected exactly one)\n\
         failed: frame exception `gone` matches 0 functions (expected exactly one)\n"
    );
    assert_eq!(
        texts[2],
        "analysis_resources: {\"work_units\":7}\n\
         Reachability over the existing resolved stack bounds (report only)\n\
         Witnesses follow first-discovery parents; they are not shortest paths.\n\
         Unmatched selectors have no linked function entry; inlined bodies are not separate entries.\n\
         observed linked implementations: 2; unmatched selectors: 1\n\
         \n\
         root\tCPU0\tverdict=reachable\tpaths=1\tholes=0\tentry=0x00001000 main\n\
         \x20 reachable\t0x00001028\tapp::render | core::fmt::write\n\
         \x20   witness: 0x00001000 main\n\
         \x20     0x00001000 --0x0000100c--> 0x00001028 core::fmt::write\n\
         \x20 proven-unreachable\t0x00002000\tdeeper\n\
         \x20 proven-unreachable\tlinked=0\tselector=missing::function\n\
         \n\
         root\tT0\tverdict=unknown\tpaths=0\tholes=1\tentry=0x00003000 task\n\
         \x20 unknown\t0x00001028\tapp::render | core::fmt::write\n\
         \x20 unknown\t0x00002000\tdeeper\n\
         \x20 unknown\tlinked=0\tselector=missing::function\n\
         \x20 hole\t0x00003004\tregister call\ttask\n\
         \x20 assumption\tthe executor invariant\n\
         \n\
         IRQ contexts: no staged interrupt table; no IRQ completeness claim.\n"
    );
    assert_eq!(
        texts[3],
        "analysis_resources: {\"work_units\":9}\n\
         expression limits: 2 functions\n\
         trap entries: 1\n\
         declared roots: 1 installed where their kinds say\n\
         \x20 0x00001000 Entry _start\n\
         layout bounds: 1\n\
         \x20 0x20000000 __stack_top\n\
         calls without a body anywhere (counted, no code): Rom 3\n\
         compiler facts' refusals: 1\n\
         \x20 0x00001000 jump table: its words\n\
         frame coverage: 8 of 10 functions have a compiler frame record; 1 reviewed, 1 unreviewed\n\
         \x20 reviewed Assembly 0x00001000 _start\n\
         \x20 unreviewed 0x00002000 helper\n\
         bootstrap stack: `bootstrap_main` needs 7500 + ? bytes, partial; budget 7168 bytes \
         (8192 bytes of `__stack_bottom`..`__stack_top` less 1024 bytes free), 332 bytes over\n\
         \x20 deepest path:\n\
         \x20       16 bootstrap_main\n\
         \x20       32 leaf\n\
         \x20 unresolved: 1 (1 register call); a hole may reach deeper\n\
         \x20   register call at 0x00002004 in leaf (needs: a known target)\n\
         CPU0 task stack: `runtime_main` needs 512 bytes, conditional (ExecutorInvariant); \
         budget 4096 bytes (4096 bytes of `TASK` less 0 bytes free), 3584 bytes of headroom\n\
         \x20 assumes the executor invariant\n\
         \x20 deepest path:\n\
         path end: stage-two entry `_runtime_start` (0x50000000); it installs its stack \
         pointer before any stack access\n\
         \x20 jump at 0x00001068 in hand_off\n\
         CPU0 task stack: 4096 bytes allocated from its proven bound\n"
    );
}

#[test]
fn a_part_reads_back_from_the_record_as_it_was_written() {
    for part in parts() {
        let bytes = serde_json::to_vec(&part).unwrap();
        assert_eq!(serde_json::from_slice::<crate::Part>(&bytes).unwrap(), part);
    }
}
