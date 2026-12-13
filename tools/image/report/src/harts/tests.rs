use super::*;

#[test]
fn the_critical_section_prints_each_root_and_its_callers() {
    let mut section = CriticalSection {
        hart: 0,
        roots: vec![
            CriticalRoot {
                label: "hart0-entry:main".into(),
                verdict: Confinement::DeclaredHart,
            },
            CriticalRoot {
                label: "hart1-exception".into(),
                verdict: Confinement::ProvenUnreachable,
            },
        ],
        callers: vec![Caller {
            name: "acquire".into(),
            address: 0x4000_0010,
        }],
    };
    assert_eq!(
        section.render(),
        "critical-section-hart=0\nroot\tverdict\nhart0-entry:main\tdeclared hart\n\
         hart1-exception\tproven unreachable\ncaller\taddress\nacquire\t0x40000010\n"
    );
    section.callers.clear();
    assert!(section.render().ends_with("caller\taddress\nnone\n"));
}

#[test]
fn the_cores_print_each_stack_and_the_starters() {
    let mut cores = Cores {
        cores: vec![
            Core {
                core: 0,
                task: CoreStack::Used { bytes: 8192 },
                interrupt: CoreStack::NotLinked,
            },
            Core {
                core: 1,
                task: CoreStack::Unused,
                interrupt: CoreStack::Unused,
            },
        ],
        starters: Vec::new(),
    };
    assert_eq!(
        cores.render(),
        "core\ttask stack\tinterrupt stack\n0\tused: 8192 bytes\tused: not linked\n\
         1\tunused: 0 bytes, no starter linked\tunused: 0 bytes, no starter linked\n"
    );
    cores.starters = vec!["start_core".into(), "start_other".into()];
    assert!(
        cores
            .render()
            .ends_with("linked starters:\n  start_core\n  start_other\n")
    );
}
