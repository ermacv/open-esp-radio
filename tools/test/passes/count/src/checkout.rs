//! The programs of a checkout: built, read, and their cases counted.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use oer_host_os_process::Parent;

use crate::asked::{At, Known};
use crate::growth::{self, Point};
use crate::places::Places;
use crate::programs::Program;
use crate::scenario::Scenario;
use crate::words::Words;
use crate::{Result, asked, build, count, image, names, never, programs, radio, run, spread};

/// How the words of a checkout are read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Read {
    /// Every one is of the form of this tool's revision, and every step a function.
    Whole,
    /// Of another revision's: what is said otherwise there is left out, as long as the counts are right without it.
    AsFarAsTheyGo,
}

/// What is asked of a checkout.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asked<'a> {
    /// One program by its name, and the image whose numbers it has in place of its own.
    pub(crate) program: Option<&'a str>,
    pub(crate) image: Option<&'a str>,
    /// An ELF in place of building it.
    pub(crate) elf: Option<&'a Path>,
    /// What the names of the cases hold.
    pub(crate) case: &'a str,
    /// The one point of the ways that it names; every one where none is asked for.
    pub(crate) at: Option<&'a At>,
    pub(crate) words: Read,
    /// So many checkouts are built at once.
    pub(crate) checkouts: u64,
}

/// What a checkout's cases came to.
#[derive(Default)]
pub(crate) struct Counted {
    pub(crate) cases: Vec<count::Case>,
    /// Of each that did not come to its end, its name and why.
    pub(crate) failed: Vec<String>,
    /// Of each that its image has no room for, its name and what it asks for.
    pub(crate) left_out: Vec<String>,
    /// The functions of its programs.
    pub(crate) functions: never::Functions,
}

/// A program that is built and read, and those of its cases that are counted.
pub(crate) struct Ready {
    name: String,
    pub(crate) image: image::Image,
    pub(crate) misaligned: oer_build_chip_facts::MisalignedAccess,
    bus: programs::Bus,
    words: Arc<Words>,
    /// The packages that stand around what is counted.
    pub(crate) around: Vec<String>,
    /// By their places among the image's.
    cases: Vec<usize>,
    /// Every case and every way that it has.
    known: BTreeSet<Known>,
}

/// Why nothing of `programs` is counted where a case is `asked` for that none of them has; nothing where one has it.
pub(crate) fn nothing_asked(programs: &[Ready], asked: &Asked<'_>) -> Option<String> {
    if programs.iter().any(|program| !program.cases.is_empty()) {
        return None;
    }
    let known = programs.iter().flat_map(|program| program.known.clone());
    Some(asked::refusal(asked.case, asked.at, &known.collect()))
}

/// The programs of the checkout at `root` that are `asked` for; none where no package of it has one. A program none of whose
/// cases is asked for is built all the same: it is what knows their names. With an ELF the one that is asked for is that file,
/// by the words and the bus that its package declares.
pub(crate) fn ready(parent: Parent, root: &Path, asked: &Asked<'_>) -> Result<Option<Vec<Ready>>> {
    let workspace = oer_build_image_build::manifest::workspace_metadata(parent, root)?;
    let programs = programs::of(&workspace)?;
    if programs.is_empty() {
        return Ok(None);
    }
    let wanted = programs::asked(programs, asked.program, asked.image)?;
    let built = match (asked.elf, wanted.as_slice()) {
        (Some(elf), [of]) => vec![build::Built {
            elf: std::fs::read(elf).map_err(|error| format!("{}: {error}", elf.display()))?,
            misaligned: build::misaligned(root, &of.chip)?,
        }],
        (Some(_), _) => return Err("one program is asked for with an ELF".into()),
        (None, wanted) => build::programs(parent, root, &workspace, wanted, asked.checkouts)?,
    };
    let programs: Vec<_> = wanted.iter().zip(built).collect();
    let ready = spread::spread(&programs, spread::cores(), |(of, built)| {
        with_words(root, of, built, asked).map_err(|error| format!("{}: {error}", of.name))
    })?;
    Ok(Some(
        ready.into_iter().collect::<std::result::Result<_, _>>()?,
    ))
}

/// The program `of`, `built`, with the words of the checkout at `root`, and those of its cases that are `asked` for.
pub(crate) fn with_words(
    root: &Path,
    of: &Program,
    built: &build::Built,
    asked: &Asked<'_>,
) -> Result<Ready> {
    let words = Arc::new(match &of.words {
        Some(named) => match asked.words {
            Read::Whole => Words::read(root, named)?,
            Read::AsFarAsTheyGo => Words::read_what_is_there(root, named)?,
        },
        None => Words::default(),
    });
    if asked.words == Read::Whole {
        image::steps_are_there(&built.elf, &words)?;
    }
    let mut image = image::Image::read(&built.elf, of.bus, &words)?;
    let (scenarios, ways) = scenarios(root, of, asked.at)?;
    let known = known(&image.cases, &ways);
    image.cases.extend(scenarios);
    // A way that grows is counted at all its points, at the one that is asked for, or at none.
    let called = |case: &image::Case| match (&case.point, asked.at) {
        (Some(point), None) => point.way.contains(asked.case),
        (Some(point), Some(at)) => point.way.contains(asked.case) && at.is(point),
        (None, None) => case.name.contains(asked.case),
        (None, Some(_)) => false,
    };
    let cases = image.cases.iter().enumerate();
    let cases = cases
        .filter(|(_, case)| called(case))
        .map(|(at, _)| at)
        .collect();
    if asked.at.is_some() {
        // By itself it is a case as any other, with its functions and its calls.
        for case in &mut image.cases {
            case.point = None;
        }
    }
    let own = of.name.replace('-', "_");
    if !names::has_one_of(image.functions.iter().map(|of| of.name.as_str()), &own) {
        return Err("the ELF has no function of this program: it is another's".into());
    }
    let mut around = words.around.clone();
    around.push(own);
    Ok(Ready {
        name: of.name.clone(),
        image,
        misaligned: built.misaligned,
        bus: of.bus,
        words,
        around,
        cases,
        known,
    })
}

/// What a program has: of its `cases` each that stands by itself, and each way once; and the `ways` of its scenarios.
fn known(cases: &[image::Case], ways: &[Known]) -> BTreeSet<Known> {
    let own = cases.iter().map(|case| match &case.point {
        Some(point) => Known {
            name: point.way.clone(),
            axes: point.at.iter().map(|(axis, _)| axis.clone()).collect(),
        },
        None => Known {
            name: case.name.clone(),
            axes: Vec::new(),
        },
    });
    own.chain(ways.iter().cloned()).collect()
}

/// The cases of the scenarios in the checkout at `root` that the program `of` plays, each choice of their lists one, or each of
/// them `at` the numbers that are asked for; and by what each scenario is known.
fn scenarios(root: &Path, of: &Program, at: Option<&At>) -> Result<(Vec<image::Case>, Vec<Known>)> {
    let (Some(plays), Some(directory)) = (&of.plays, &of.scenarios) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut files = Vec::new();
    for entry in
        std::fs::read_dir(root.join(directory)).map_err(|error| format!("{directory}: {error}"))?
    {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.ends_with(".pass") {
            files.push(format!("{directory}/{name}"));
        }
    }
    files.sort();
    let (mut cases, mut known) = (Vec::new(), Vec::new());
    for file in files {
        let text = std::fs::read_to_string(root.join(&file))
            .map_err(|error| format!("{file}: {error}"))?;
        let scenario = Scenario::read(&file, &text)?;
        for plays in plays.split(", ") {
            if !radio::is_of(&scenario, plays) {
                continue;
            }
            let way = format!("{plays}, {}", scenario.name.replace('-', " "));
            let choices = scenario.choices();
            let axes = choices.first().map_or(Vec::new(), |(choice, _)| {
                choice.iter().map(|(axis, _)| axis.clone()).collect()
            });
            known.push(Known {
                name: way.clone(),
                axes,
            });
            let choices = match at {
                Some(At(numbers)) => scenario.choice_at(numbers).into_iter().collect(),
                None => choices,
            };
            for (choice, one) in choices {
                let play = radio::play(&one, plays)?;
                let point = (!choice.is_empty()).then(|| Point {
                    way: way.clone(),
                    at: choice,
                });
                cases.push(image::Case {
                    at: u32::MAX,
                    name: point.as_ref().map_or_else(|| way.clone(), growth::name),
                    numbers: [0; 2],
                    point,
                    entry: image::At::new(0),
                    together: play.together(),
                    play: Some(Arc::new(play)),
                });
            }
        }
    }
    Ok((cases, known))
}

/// The cases of `checkouts`, each run by itself, with all the cores for all of them.
pub(crate) fn cases(checkouts: &[&[Ready]]) -> Result<Vec<Counted>> {
    let programs = checkouts.iter().enumerate();
    let programs: Vec<_> = programs
        .flat_map(|(of, checkout)| checkout.iter().map(move |program| (of, program)))
        .map(|(of, program)| {
            let places = Places::of(&program.image, &program.words, &program.around);
            (of, program, places)
        })
        .collect();
    let mut work = Vec::new();
    for (of, program, places) in &programs {
        work.extend(
            program
                .cases
                .iter()
                .map(|case| (*of, *program, places, *case)),
        );
    }
    let results = spread::spread(&work, spread::cores(), |(_, program, places, at)| {
        let case = program.image.cases.get(*at);
        let case = case.ok_or((false, "the program has no such case".to_owned()))?;
        let told = (program.bus, &program.words, *places);
        count::count(&program.image, case, program.misaligned, told)
            .map(|counted| count::Case {
                program: program.name.clone(),
                ..counted
            })
            .map_err(|error| {
                let is_left_out = error.is::<run::LeftOut>();
                (is_left_out, format!("{}: {error}", case.name))
            })
    })?;
    let mut counted: Vec<_> = checkouts.iter().map(|_| Counted::default()).collect();
    for ((of, ..), result) in work.iter().zip(results) {
        if let Some(counted) = counted.get_mut(*of) {
            match result {
                Ok(case) => counted.cases.push(case),
                Err((true, why)) => counted.left_out.push(why),
                Err((false, why)) => counted.failed.push(why),
            }
        }
    }
    for (of, _, places) in &programs {
        if let Some(counted) = counted.get_mut(*of) {
            places.functions(&mut counted.functions);
        }
    }
    Ok(counted)
}
