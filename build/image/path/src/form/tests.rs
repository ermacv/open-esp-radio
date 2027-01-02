use super::*;

const CACHE: Geometry = Geometry {
    line: 64,
    sets: 256,
    ways: 2,
    ahead_from: 56,
};

fn path() -> Path {
    let function = |name: &str, octets| Function {
        name: name.into(),
        octets,
    };
    let run = |function, begins, ends, hart| Run {
        function,
        begins,
        ends,
        hart,
    };
    Path {
        elf: digest(b"the program"),
        cache: CACHE,
        functions: vec![function("a::takes", 120), function("b::gives", 131_070)],
        cases: vec![
            Case {
                name: "received".into(),
                frames: 32,
                goes: vec![
                    vec![
                        run(0, 0, 120, Hart::Radio),
                        run(1, 64, 131_070, Hart::Other),
                    ],
                    Vec::new(),
                ],
            },
            Case {
                name: "sent".into(),
                frames: 1,
                goes: vec![vec![run(1, 0, 2, Hart::Radio)]],
            },
        ],
        left_out: vec![LeftOut {
            case: "sent, 32".into(),
            why: "there is room for 4".into(),
            instead: Some("sent".into()),
        }],
    }
}

#[test]
fn what_is_written_is_read() {
    let octets = path().write().expect("it is written");
    assert_eq!(Path::read(&octets, &digest(b"the program")), Ok(path()));
}

/// The pipeline gave one program, and the answer is of another: of the last build, for instance.
#[test]
fn the_path_of_another_program_is_refused() {
    let octets = path().write().unwrap();
    let given = digest(b"another");
    assert_eq!(
        Path::read(&octets, &given),
        Err(Refusal::Elf {
            found: digest(b"the program"),
            given
        })
    );
}

/// Another version is told as such, whatever else its head has.
#[test]
fn a_path_of_another_version_is_refused_as_one() {
    let octets = b"{\"path\":1,\"something\":\"new\"}\n";
    assert_eq!(Path::read(octets, ""), Err(Refusal::Version { found: 1 }));
}

#[test]
fn a_path_that_is_cut_or_goes_on_is_refused() {
    let whole = path().write().unwrap();
    let given = digest(b"the program");
    let told = 24;
    for (octets, found) in [
        (whole[..whole.len() - 1].to_vec(), 23),
        (whole[..whole.len() - 24].to_vec(), 0),
        ([whole.as_slice(), &[0]].concat(), 25),
    ] {
        assert_eq!(
            Path::read(&octets, &given),
            Err(Refusal::Length { found, told })
        );
    }
    for octets in [&b""[..], b"{\"path\":2", b"nothing\n"] {
        assert!(matches!(Path::read(octets, ""), Err(Refusal::Head(_))));
    }
}

/// A stretch is some of its function's code, by halfwords: nothing else is written, and nothing else is read.
#[test]
fn a_stretch_outside_its_function_is_refused_on_both_sides() {
    let at = |function, begins, ends| Run {
        function,
        begins,
        ends,
        hart: Hart::Radio,
    };
    for wrong in [
        at(2, 0, 2),
        at(0, 0, 122),
        at(0, 4, 4),
        at(0, 1, 4),
        at(0, 0, 3),
    ] {
        let mut path = path();
        path.cases[1].goes[0][0] = wrong;
        assert!(
            matches!(path.write(), Err(Refusal::Run { case, .. }) if case == "sent"),
            "{wrong:?}"
        );
    }
    // The last stretch is the eight octets at the end: of a function that is not there.
    let mut octets = path().write().unwrap();
    let last = octets.len() - 8;
    octets[last] = 7;
    assert!(matches!(
        Path::read(&octets, &digest(b"the program")),
        Err(Refusal::Run { function: 7, .. })
    ));
}

#[test]
fn a_path_without_a_case_or_a_cache_is_none() {
    let mut empty = path();
    empty.cases.clear();
    assert_eq!(empty.write(), Err(Refusal::NoCase));
    for none in [
        Geometry { line: 48, ..CACHE },
        Geometry { sets: 0, ..CACHE },
        Geometry { ways: 0, ..CACHE },
        Geometry {
            ahead_from: 65,
            ..CACHE
        },
    ] {
        let mut path = path();
        path.cache = none;
        assert_eq!(path.write(), Err(Refusal::Cache(none)));
    }
}
