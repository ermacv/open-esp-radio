//! The order of the roots, and the edges that no package has.

use crate::protocols::disallowed_workspace_dependencies;
use crate::roles::{PORTABLE_GROUPS, ProtocolRole, Role, image_path, role, workspace_roles};
use crate::tree::{
    Built, Member, member, normal_dependencies, packages, read_toml, root, scoped_dependencies,
    workspace_members, workspace_package_paths,
};
use oer_host_os_files::Host;
use std::collections::{BTreeMap, BTreeSet};

/// An edge a structure rule forbids, from the dependent's path to the
/// dependency's path.
pub(crate) type Edge = (String, String);

/// The packages whose normal dependencies include a package that `forbids`
/// them, as path edges.
pub(crate) fn forbidden_edges(
    members: &[Member],
    forbids: impl Fn(&Member, &Member) -> bool,
) -> BTreeSet<Edge> {
    let by_name = members
        .iter()
        .map(|member| (member.name.as_str(), member))
        .collect::<BTreeMap<_, _>>();
    members
        .iter()
        .flat_map(|from| {
            from.dependencies
                .iter()
                .filter_map(|name| by_name.get(name.as_str()))
                .filter(|to| forbids(from, to))
                .map(|to| (from.path.clone(), to.path.clone()))
        })
        .collect()
}

/// An edge the tree still has against a rule, with what removes it. The
/// list of a rule only shrinks; `docs/repository-layout.md` states each entry.
pub(crate) type Deviation = (&'static str, &'static str, &'static str);

/// Compares the edges a rule finds with its known deviations: a new edge and
/// an entry whose edge is gone both fail.
pub(crate) fn deviation_differences(found: &BTreeSet<Edge>, known: &[Deviation]) -> Vec<String> {
    let known_edges = known
        .iter()
        .map(|(from, to, _)| ((*from).to_owned(), (*to).to_owned()))
        .collect::<BTreeSet<_>>();
    let new = found
        .difference(&known_edges)
        .map(|(from, to)| format!("new: {from} -> {to}"));
    let stale = known_edges
        .difference(found)
        .map(|(from, to)| format!("gone, drop the entry: {from} -> {to}"));
    new.chain(stale).collect()
}

/// The members with their build dependencies counted as edges too: a build
/// script that names a package carries its knowledge as well.
fn with_build_edges(members: Vec<Member>) -> Vec<Member> {
    members
        .into_iter()
        .map(|mut member| {
            let build = std::mem::take(&mut member.build_dependencies);
            member.dependencies.extend(build);
            member
        })
        .collect()
}

/// The one image another may take: `hil/images/<image>-two-harts`, `hil/images/<image>-small` and
/// `hil/images/<image>-he` are the image of its name in another form, since the number of harts, the memory of a
/// radio and its highest format are words of the manifest, and what they start is the library of the first. And
/// `hil/images/<one>-and-<other>` is both images on one radio, which takes what each has of its role.
pub(crate) fn a_form_of_the_same_image(from: &str, to: &str) -> bool {
    to.starts_with("hil/images/")
        && ["-two-harts", "-small", "-he"]
            .into_iter()
            .any(|form| from.strip_suffix(form) == Some(to))
        || to.starts_with("hil/images/")
            && from
                .strip_prefix("hil/images/")
                .and_then(|name| name.split_once("-and-"))
                .is_some_and(|(one, other)| {
                    to.strip_prefix("hil/images/")
                        .is_some_and(|to| to == one || to == other)
                })
}

/// A probe over an image takes that image's library, whose start it is: what it asks is asked of the image as it is.
pub(crate) fn a_probe_over_an_image(from: &str, to: &str) -> bool {
    from.starts_with("hil/probes/") && to.starts_with("hil/images/")
}

fn image_or_program(from: &Member, to: &Member) -> bool {
    (image_path(&to.path)
        && !a_form_of_the_same_image(&from.path, &to.path)
        && !a_probe_over_an_image(&from.path, &to.path))
        || (on_the_developers_machine(&to.path) && to.executable)
}

#[test]
fn an_image_is_taken_by_its_forms_and_a_probe_alone() {
    assert!(a_probe_over_an_image(
        "hil/probes/example",
        "hil/images/example"
    ));
    assert!(!a_probe_over_an_image(
        "hil/probes/example",
        "hil/probes/other"
    ));
    assert!(!a_probe_over_an_image(
        "hil/scenarios/example",
        "hil/images/example"
    ));
    let image = "hil/images/example";
    for form in [
        "hil/images/example-two-harts",
        "hil/images/example-small",
        "hil/images/example-he",
    ] {
        assert!(a_form_of_the_same_image(form, image), "{form}");
    }
    let both = "hil/images/example-and-another";
    for one in [image, "hil/images/another"] {
        assert!(a_form_of_the_same_image(both, one), "{one}");
    }
    assert!(!a_form_of_the_same_image(both, "hil/images/third"));
    assert!(!a_form_of_the_same_image(image, both));
    for from in [
        "hil/images/other-two-harts",
        "hil/images/other-small",
        "hil/images/other",
        image,
    ] {
        assert!(!a_form_of_the_same_image(from, image), "{from}");
    }
    assert!(!a_form_of_the_same_image(
        "hil/probes/example-two-harts",
        "hil/probes/example"
    ));
}

fn family_reaches_a_chip(from: &Member, to: &Member) -> bool {
    from.path.starts_with("soc/espressif/family/")
        && to.path.starts_with("soc/")
        && !to.path.starts_with("soc/espressif/family/")
}

fn portable_reaches_a_protocol_or_a_chip(from: &Member, to: &Member) -> bool {
    from.path.starts_with("portable/")
        && (to.path.starts_with("protocols/") || to.path.starts_with("soc/"))
}

/// A package that is no host tool depends on no host tool (role `Tool`,
/// `hil/scenarios/*` among them) through a normal dependency: so what a host
/// tool takes, test support and a dependency's `test-support` among it,
/// reaches no image and no library build of a product package.
fn product_reaches_a_tool(from: &Member, to: &Member) -> bool {
    role(&to.path) == Some(Role::Tool) && role(&from.path) != Some(Role::Tool)
}

/// Nothing depends on an image or on a host program (a package of a root of
/// the developer's machine with a binary target) through a normal dependency.
const NO_EDGE_ON_AN_IMAGE_OR_PROGRAM: &[Deviation] = &[];

/// `soc/espressif/family` depends on no chip, through a normal or a build
/// dependency: it is the family below them.
const FAMILY_BELOW_THE_CHIPS: &[Deviation] = &[];

/// `portable` depends on no protocol and no chip.
const PORTABLE_BELOW_THE_PROTOCOLS: &[Deviation] = &[];

#[test]
fn no_product_package_reaches_a_host_tool() {
    let found = forbidden_edges(&workspace_members(), product_reaches_a_tool);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_tool_rule_refuses_an_edge_from_a_product_and_takes_one_between_tools() {
    let member = |path: &str, dependencies: &[&str]| Member {
        path: path.to_owned(),
        name: path.to_owned(),
        executable: false,
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
        build_dependencies: BTreeSet::new(),
    };
    let tool = "tools/vendor/run";
    let members = [
        member(tool, &["portable/machine/model", "analysis/elf"]),
        member("analysis/elf", &[]),
        member("hil/scenarios/aes", &["analysis/elf"]),
        member(
            "soc/espressif/esp32s31/hal",
            &["portable/machine/model", tool],
        ),
        member("portable/time/values", &["analysis/elf"]),
        member("portable/machine/model", &["analysis/elf"]),
        member("examples/example", &["hil/scenarios/aes"]),
    ];
    assert_eq!(
        forbidden_edges(&members, product_reaches_a_tool),
        BTreeSet::from(
            [
                ("soc/espressif/esp32s31/hal", tool),
                ("portable/time/values", "analysis/elf"),
                ("portable/machine/model", "analysis/elf"),
                ("examples/example", "hil/scenarios/aes"),
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

/// Whether the code of the package at `path` is a product's: it runs on the
/// chip or is part of an image's sources. `portable/` libraries are outside:
/// a tool may build on them.
fn compiled_for_a_product(path: &str) -> bool {
    (["soc/", "protocols/", "hil/", "examples/"]
        .iter()
        .any(|root| path.starts_with(root))
        && !on_the_developers_machine(path))
        || path == "oer"
        || path.starts_with("oer/")
}

/// The product packages a build recipe compiles for the host: for every
/// package, what its `[build-dependencies]` reach through normal
/// dependencies, as (the recipe's package, the product package reached).
fn recipes_compiling_a_product(members: &[Member]) -> BTreeSet<Edge> {
    let by_name = members
        .iter()
        .map(|member| (member.name.as_str(), member))
        .collect::<BTreeMap<_, _>>();
    let mut found = BTreeSet::new();
    for recipe in members {
        let mut seen = BTreeSet::new();
        let mut next = recipe
            .build_dependencies
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        while let Some(name) = next.pop() {
            if !seen.insert(name) {
                continue;
            }
            let Some(member) = by_name.get(name) else {
                continue;
            };
            if compiled_for_a_product(&member.path) {
                found.insert((recipe.path.clone(), member.path.clone()));
            }
            next.extend(member.dependencies.iter().map(String::as_str));
        }
    }
    found
}

/// A crate's code and its build recipe are two things: no recipe compiles
/// the code of a crate of `soc/`, `protocols/`, `oer/`, `hil/` or
/// `examples/` for the host (CLAUDE.md, "Where code goes").
#[test]
fn no_build_recipe_compiles_a_product_crate() {
    let found = recipes_compiling_a_product(&workspace_members());
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_recipe_rule_follows_a_tool_to_a_product_and_spares_portable() {
    let member = |path: &str, dependencies: &[&str], build: &[&str]| Member {
        path: path.to_owned(),
        name: path.to_owned(),
        executable: false,
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
        build_dependencies: build.iter().map(|name| (*name).to_owned()).collect(),
    };
    let members = [
        // A recipe on a tool alone, whose closure is tools and portable/.
        member(
            "soc/espressif/esp32s31/platform/layout",
            &["soc/espressif/family/contracts/layout"],
            &["build/chip/render"],
        ),
        member("build/chip/render", &["build/chip/facts"], &[]),
        member("build/chip/facts", &["portable/machine/isa"], &[]),
        member("portable/machine/isa", &[], &[]),
        // A tool that reaches a product's code: every recipe on it does.
        member(
            "build/link/script",
            &["soc/espressif/family/contracts/layout"],
            &[],
        ),
        member(
            "soc/espressif/family/contracts/layout",
            &["portable/memory/placement"],
            &[],
        ),
        member("portable/memory/placement", &[], &[]),
        member("hil/probes/port", &[], &["build/link/script"]),
        // A recipe on a product crate directly, and on `oer`.
        member(
            "soc/espressif/esp32s31/hal",
            &[],
            &["soc/espressif/esp32s31/platform/layout"],
        ),
        member("examples/blink", &[], &["oer"]),
        member("oer", &["portable/memory/placement"], &[]),
        // A tool's own recipe is a recipe too.
        member("build/image/build", &[], &["hil/probes/port"]),
    ];
    assert_eq!(
        recipes_compiling_a_product(&members),
        BTreeSet::from(
            [
                ("hil/probes/port", "soc/espressif/family/contracts/layout"),
                (
                    "soc/espressif/esp32s31/hal",
                    "soc/espressif/esp32s31/platform/layout"
                ),
                (
                    "soc/espressif/esp32s31/hal",
                    "soc/espressif/family/contracts/layout"
                ),
                ("examples/blink", "oer"),
                ("build/image/build", "hil/probes/port"),
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

/// Whether `path` lies in a root of the developer's machine alone, or in the
/// host's half of the checks on hardware.
pub(crate) fn on_the_developers_machine(path: &str) -> bool {
    [
        "host-os/",
        "tools/",
        "build/",
        "analysis/",
        "board/",
        "lab/",
        "hil/host/",
    ]
    .iter()
    .any(|root| path.starts_with(root))
}

/// Whether a package under `analysis/` may depend on the workspace package at
/// `path`: the analyzer and `portable/`.
fn analysis_may_take(path: &str) -> bool {
    path.starts_with("analysis/") || path.starts_with("portable/")
}

/// The edges, normal, build and dev, by which a package under `root` takes a
/// workspace package `may_take` refuses it.
fn root_breaches(
    root: &str,
    may_take: fn(&str) -> bool,
    packages: &BTreeMap<String, toml::Value>,
    workspace: &toml::Value,
    paths: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    packages
        .iter()
        .filter(|(path, _)| path.starts_with(root))
        .flat_map(|(from, manifest)| {
            ["dependencies", "build-dependencies", "dev-dependencies"]
                .into_iter()
                .flat_map(move |table| {
                    disallowed_workspace_dependencies(
                        &scoped_dependencies(manifest, workspace, table),
                        paths,
                        |_, path| may_take(path),
                    )
                    .into_iter()
                    .map(move |breach| format!("{from} [{table}]: {breach}"))
                })
        })
        .collect()
}

/// The analyzer names no vendor, no chip and nothing of this repository but
/// `portable/`: a package under `analysis/` depends only on the two, with no
/// exception.
#[test]
fn the_analyzer_takes_only_the_analyzer_and_portable() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let packages = packages(&root);
    let found = root_breaches(
        "analysis/",
        analysis_may_take,
        &packages,
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_analyzer_rule_refuses_every_edge_but_its_own() {
    let paths: BTreeMap<String, String> = [
        ("oer-analysis-elf", "analysis/elf"),
        ("oer-portable-time-values", "portable/time/values"),
        ("oer-host-os-files", "host-os/files"),
        ("oer-tools-test-layers", "tools/test/layers"),
        (
            "oer-soc-espressif-esp32s31-hal",
            "soc/espressif/esp32s31/hal",
        ),
        ("oer-build-chip-facts", "build/chip/facts"),
        ("oer-build-pins-artifacts", "build/pins/artifacts"),
        ("oer-tools-vendor-run", "tools/vendor/run"),
        ("oer-build-chip-profile", "build/chip/profile"),
    ]
    .into_iter()
    .map(|(name, path)| (name.to_owned(), path.to_owned()))
    .collect();
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let manifest = |table: &str, names: &[&str]| -> toml::Value {
        let entries: String = names
            .iter()
            .map(|name| format!("{name} = {{ path = \"x\" }}\n"))
            .collect();
        toml::from_str(&format!("[{table}]\n{entries}")).expect("manifest")
    };
    let of = |path: &str, manifest: toml::Value| {
        root_breaches(
            "analysis/",
            analysis_may_take,
            &BTreeMap::from([(path.to_owned(), manifest)]),
            &workspace,
            &paths,
        )
    };
    let own = ["oer-analysis-elf", "oer-portable-time-values", "clap"];
    for table in ["dependencies", "build-dependencies", "dev-dependencies"] {
        assert!(of("analysis/riscv-execute", manifest(table, &own)).is_empty());
        for refused in [
            "oer-soc-espressif-esp32s31-hal",
            "oer-build-chip-facts",
            "oer-build-pins-artifacts",
            "oer-tools-vendor-run",
            "oer-build-chip-profile",
            "oer-tools-test-layers",
            "oer-host-os-files",
        ] {
            assert_eq!(
                of("analysis/riscv-execute", manifest(table, &[refused])).len(),
                1,
                "{table} {refused}"
            );
        }
        // The command line is judged as every other package.
        assert_eq!(
            of(
                "analysis/cli",
                manifest(table, &["oer-build-pins-artifacts", "oer-build-chip-facts"])
            )
            .len(),
            2,
            "{table}"
        );
    }
    // A package outside `analysis` is not judged.
    assert!(
        of(
            "tools/vendor/run",
            manifest("dependencies", &["oer-soc-espressif-esp32s31-hal"])
        )
        .is_empty()
    );
}

/// The computer's system is under all host code but the analyzer's: a package of `host-os/` knows
/// nothing of the repository but `portable/` and `host-os/`, by any edge.
#[test]
fn the_computers_system_takes_portable_alone() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let found = root_breaches(
        "host-os/",
        |path| path.starts_with("host-os/") || path.starts_with("portable/"),
        &packages(&root),
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert!(found.is_empty(), "{found:?}");
}

/// The roots in the order of what their code knows: the chip's, from nothing
/// outside to an application, then the computer's, from its system to
/// several roots at once; `hil/` holds both sides of a check.
pub(crate) const ROOTS: [&str; 13] = [
    "portable",
    "ip",
    "protocols",
    "soc",
    "oer",
    "examples",
    "host-os",
    "analysis",
    "build",
    "board",
    "lab",
    "hil",
    "tools",
];

/// The place of the root of `path` in [`ROOTS`].
fn root_place(path: &str) -> Option<usize> {
    let root = path.split('/').next()?;
    ROOTS.iter().position(|known| *known == root)
}

/// Whether the code of `from` uses code that knows more than it does: a
/// package of a later root. A recipe is a relation of its own.
fn uses_a_later_root(from: &Member, to: &Member) -> bool {
    root_place(&from.path) < root_place(&to.path)
}

/// What knows less is used by what knows more, never the reverse: a package
/// uses its own root and those before it (CLAUDE.md, "Where code goes").
#[test]
fn a_package_uses_its_own_root_and_those_before_it() {
    let members = workspace_members();
    let unknown = members
        .iter()
        .map(|member| &member.path)
        .filter(|path| root_place(path).is_none())
        .collect::<Vec<_>>();
    assert!(unknown.is_empty(), "packages of no root: {unknown:?}");
    let found = forbidden_edges(&members, uses_a_later_root);
    assert!(found.is_empty(), "{found:?}");
    let edges = [
        member("portable/a", "a", Built::Library, &["b"]),
        member("soc/b", "b", Built::Library, &["a", "c"]),
        member("host-os/c", "c", Built::Library, &["a"]),
        member("tools/d", "d", Built::Library, &["a", "b", "c", "e"]),
        member("lab/e", "e", Built::Library, &["d"]),
    ];
    assert_eq!(
        forbidden_edges(&edges, uses_a_later_root),
        BTreeSet::from(
            [
                ("portable/a", "soc/b"),
                ("soc/b", "host-os/c"),
                ("lab/e", "tools/d")
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

/// What runs a package's compile-fail cases: it knows no package, and its users
/// are tests alone.
const UI_CASES: &str = "tools/test/ui-cases";

/// A test joins what it tests, so it lies with the one that knows more: tests
/// keep the order of the roots too, but for the runner of compile-fail cases.
#[test]
fn a_package_s_tests_keep_the_order_of_the_roots() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let (packages, paths) = (packages(&root), workspace_package_paths());
    let found = packages
        .iter()
        .flat_map(|(from, manifest)| {
            let tests = scoped_dependencies(manifest, &workspace["workspace"], "dev-dependencies");
            disallowed_workspace_dependencies(&tests, &paths, |_, to| {
                to == UI_CASES || root_place(to) <= root_place(from)
            })
            .into_iter()
            .map(move |breach| format!("{from} [dev-dependencies]: {breach}"))
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(found, BTreeSet::new());
}

/// The image's maker names a chip's bootstrap by the chip's id alone, so only
/// the tree says whether there is such a package.
#[test]
fn a_chip_s_bootstrap_is_the_package_the_image_s_maker_names() {
    let paths = workspace_package_paths();
    let staged = oer_build_chip_profile::Profile::all(&Host, &root())
        .expect("the chips' profiles")
        .into_iter()
        .filter(|profile| profile.facts.staged.is_some())
        .map(|profile| (profile.facts.id.clone(), profile.bootstrap_package()))
        .collect::<Vec<_>>();
    assert!(!staged.is_empty());
    for (chip, package) in staged {
        assert_eq!(
            paths.get(&package),
            Some(&format!("soc/espressif/{chip}/bootstrap")),
            "{package}"
        );
    }
}

/// The folders at `depth` that use one another in a circle: each with the
/// others it reaches and is reached from. A package less deep is its own
/// folder.
fn folder_circles(members: &[Member], depth: usize) -> BTreeSet<BTreeSet<String>> {
    let folder = |path: &str| path.split('/').take(depth).collect::<Vec<_>>().join("/");
    let mut uses = BTreeMap::<String, BTreeSet<String>>::new();
    for (from, to) in forbidden_edges(members, |_, _| true) {
        let (from, to) = (folder(&from), folder(&to));
        if from != to {
            uses.entry(from).or_default().insert(to);
        }
    }
    let reached = uses
        .keys()
        .map(|start| {
            let mut seen = BTreeSet::new();
            let mut next = vec![start];
            while let Some(from) = next.pop() {
                for to in uses.get(from).into_iter().flatten() {
                    if seen.insert(to.clone()) {
                        next.push(to);
                    }
                }
            }
            (start.clone(), seen)
        })
        .collect::<BTreeMap<_, _>>();
    reached
        .iter()
        .filter(|(folder, reaches)| reaches.contains(*folder))
        .map(|(folder, reaches)| {
            reaches
                .iter()
                .filter(|to| reached.get(*to).is_some_and(|back| back.contains(folder)))
                .cloned()
                .collect()
        })
        .collect()
}

/// The words for an interface that is no `contracts/`.
const OTHER_WORDS_FOR_A_CONTRACT: [&str; 6] =
    ["port", "ports", "interface", "interfaces", "api", "traits"];

/// An interface that two sides agree on, so that neither knows the other, is
/// a package under `contracts/` and is called by no other word.
#[test]
fn an_interface_is_a_contract_by_name() {
    let other = |path: &str| {
        path.split('/')
            .any(|part| OTHER_WORDS_FOR_A_CONTRACT.contains(&part))
    };
    let found = workspace_package_paths()
        .into_values()
        .filter(|path| other(path))
        .collect::<Vec<_>>();
    assert!(found.is_empty(), "{found:?}");
    assert!(other("protocols/example/port") && other("ip/v/interfaces/example"));
    // The hardware's own name is no word for an interface.
    assert!(!other("portable/bus/contracts/command-port"));
}

/// Cargo refuses a circle of packages and sees none of folders: no two
/// folders of one level use each other in a circle, at any level.
#[test]
fn no_folders_of_one_level_use_one_another_in_a_circle() {
    let members = workspace_members();
    let deepest = members
        .iter()
        .map(|member| member.path.split('/').count())
        .max()
        .unwrap_or_default();
    for depth in 1..=deepest {
        let circles = folder_circles(&members, depth);
        assert!(circles.is_empty(), "at level {depth}: {circles:?}");
    }
    // Four packages without a circle, two of whose folders have one.
    let members = [
        member("a/x", "ax", Built::Library, &["by"]),
        member("a/z", "az", Built::Library, &[]),
        member("b/y", "by", Built::Library, &["az"]),
        member("c", "c", Built::Library, &["ax", "by"]),
    ];
    assert_eq!(
        folder_circles(&members, 1),
        BTreeSet::from([BTreeSet::from(["a".to_owned(), "b".to_owned()])])
    );
    assert!(folder_circles(&members, 2).is_empty());
}

/// Whether a package under `board/` may depend on the workspace package at
/// `path`: anything of the host's but the laboratory.
fn board_may_take(path: &str) -> bool {
    path.starts_with("portable/")
        // What a board's program says to its host.
        || path.starts_with("protocols/host-link/")
        // What a boot leaves in the chip's memory for whoever looks at it.
        || path == "soc/espressif/family/starts"
        || (on_the_developers_machine(path)
            && !path.starts_with("lab/")
            && !path.starts_with("hil/host/"))
}

/// Who has a board and no laboratory needs nothing of `lab/`: no package
/// of `board/` takes it, by any edge.
#[test]
fn a_board_needs_no_laboratory() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let found = root_breaches(
        "board/",
        board_may_take,
        &packages(&root),
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert!(found.is_empty(), "{found:?}");
    assert!(board_may_take("build/image/bundle") && board_may_take("board/identity"));
    for refused in [
        "lab/model",
        "hil/host/harness",
        "soc/espressif/esp32s31/hal",
        "oer",
    ] {
        assert!(!board_may_take(refused), "{refused}");
    }
}

/// Whether a package under `build/` may depend on the workspace package at
/// `path`: what an image is made with stands on the analyzer, the computer's
/// system, `portable/` and the form of a program's lines; its tests also on the compile-fail cases' runner.
fn build_may_take(path: &str) -> bool {
    ["build/", "analysis/", "portable/", "host-os/"]
        .iter()
        .any(|root| path.starts_with(root))
        // How a program's texts lie in its ELF, of which the build makes their tables.
        || path.starts_with("protocols/host-link/")
        || path == "tools/test/ui-cases"
}

/// The edges from `build/` into a chip's code: a test that holds what the tool
/// renders against what the chip's code has.
const BUILD_ON_A_CHIP: [&str; 3] = [
    "build/chip/profile [dev-dependencies]: oer-soc-espressif-esp32s31-platform-layout (soc/espressif/esp32s31/platform/layout)",
    "build/chip/profile [dev-dependencies]: oer-soc-espressif-family-contracts-layout (soc/espressif/family/contracts/layout)",
    "build/chip/profile [dev-dependencies]: oer-soc-espressif-family-memory-map (soc/espressif/family/memory-map)",
];

/// `cargo fw` and the harness of the scenarios work on anybody's board, and know of a laboratory by the way to a board
/// alone: what a lease, a claim's queue or an owner is stays behind it.
#[test]
fn who_works_on_a_board_knows_of_the_laboratory_by_the_way_to_it_alone() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    for program in ["tools/fw", "hil/host/"] {
        let found = root_breaches(
            program,
            |path| !path.starts_with("lab/") || path == "lab/access",
            &packages(&root),
            &workspace["workspace"],
            &workspace_package_paths(),
        );
        assert!(found.is_empty(), "{found:?}");
    }
}

/// How an image comes of facts and code needs no board, no laboratory and no
/// comparison with a vendor.
#[test]
fn what_an_image_is_made_with_stands_below_every_program() {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let found = root_breaches(
        "build/",
        build_may_take,
        &packages(&root),
        &workspace["workspace"],
        &workspace_package_paths(),
    );
    assert_eq!(found, BUILD_ON_A_CHIP.map(str::to_owned).into());
    for refused in [
        "board/device",
        "lab/model",
        "board/host-link",
        "tools/fw",
        "tools/vendor/run",
        "soc/espressif/esp32s31/hal",
    ] {
        assert!(!build_may_take(refused), "{refused}");
    }
}

/// The group of `portable/` that holds the package at `path`.
fn portable_group(path: &str) -> Option<&str> {
    path.strip_prefix("portable/")?.split('/').next()
}

/// Whether a package of `portable/` at `from` may stand on the one at `to`:
/// on what data is said in, and on its own group; the registers' model, whose
/// devices take time, on the time's too.
fn group_may_take(from: &str, to: &str) -> bool {
    let group = portable_group(to);
    group.is_none()
        || group == Some("values")
        || group == portable_group(from)
        || (from == "portable/machine/model" && group == Some("time"))
}

/// Each group of `portable/` stands on `values/` and on itself, but for the
/// registers' model.
#[test]
fn a_group_of_portable_stands_on_values_and_itself() {
    let found = forbidden_edges(&with_build_edges(workspace_members()), |from, to| {
        from.path.starts_with("portable/") && !group_may_take(&from.path, &to.path)
    });
    assert!(found.is_empty(), "{found:?}");
    for (from, to, may) in [
        (
            "portable/bus/byte-registers",
            "portable/values/bounded",
            true,
        ),
        (
            "portable/time/contracts/clock",
            "portable/time/values",
            true,
        ),
        ("portable/memory/hand-over", "portable/memory/waker", true),
        ("portable/machine/model", "portable/time/model", true),
        ("portable/machine/mmio", "portable/time/values", false),
        ("portable/values/bounded", "portable/time/values", false),
        ("portable/records/trace", "portable/machine/mmio", false),
        ("portable/crypto/modes", "portable/memory/hand-over", false),
    ] {
        assert_eq!(group_may_take(from, to), may, "{from} -> {to}");
    }
}

#[test]
fn a_library_of_portable_lies_in_a_group() {
    let outside = packages(&root())
        .into_keys()
        .filter(|path| portable_group(path).is_some_and(|group| !PORTABLE_GROUPS.contains(&group)))
        .collect::<Vec<_>>();
    assert!(outside.is_empty(), "{outside:?}");
}

/// What a recipe may not reach: what fetches from a network, reads a vendor's
/// file or starts a program.
fn no_recipe_reaches(path: &str) -> bool {
    path.starts_with("build/pins/") || path == "build/image/esp-idf" || path == "host-os/process"
}

/// The recipes of `members` against their rule: a recipe of a package that is
/// no host code names packages of `build/` alone, and none reaches what
/// [`no_recipe_reaches`] names.
fn recipe_breaches(members: &[Member]) -> BTreeSet<Edge> {
    let by_name = members
        .iter()
        .map(|member| (member.name.as_str(), member))
        .collect::<BTreeMap<_, _>>();
    let mut found = BTreeSet::new();
    for recipe in members
        .iter()
        .filter(|member| !on_the_developers_machine(&member.path))
    {
        let mut next = recipe
            .build_dependencies
            .iter()
            .filter_map(|name| by_name.get(name.as_str()))
            .collect::<Vec<_>>();
        for named in &next {
            if !named.path.starts_with("build/") {
                found.insert((recipe.path.clone(), named.path.clone()));
            }
        }
        let mut seen = BTreeSet::new();
        while let Some(member) = next.pop() {
            if !seen.insert(member.path.as_str()) {
                continue;
            }
            if no_recipe_reaches(&member.path) {
                found.insert((recipe.path.clone(), member.path.clone()));
            }
            next.extend(
                member
                    .dependencies
                    .iter()
                    .filter_map(|name| by_name.get(name.as_str())),
            );
        }
    }
    found
}

#[test]
fn a_recipe_names_what_an_image_is_made_with_and_opens_nothing_outside() {
    let found = recipe_breaches(&workspace_members());
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_recipe_rule_refuses_another_root_and_a_pin_behind_a_render() {
    let with = |path: &str, dependencies: &[&str], build: &[&str]| Member {
        build_dependencies: build.iter().map(|name| (*name).to_owned()).collect(),
        ..member(path, path, Built::Library, dependencies)
    };
    let members = [
        with("soc/a", &[], &["build/chip/render"]),
        with("soc/b", &[], &["tools/vendor/run", "cc"]),
        with("ip/c", &[], &["build/registers/shape"]),
        with("tools/fw", &[], &["tools/vendor/run"]),
        with("build/chip/render", &["build/chip/facts"], &[]),
        with("build/chip/facts", &["host-os/files"], &[]),
        with("build/registers/shape", &["build/registers/model"], &[]),
        with("build/registers/model", &["build/pins/artifacts"], &[]),
        with("build/pins/artifacts", &["host-os/process"], &[]),
        with("host-os/process", &[], &[]),
        with("host-os/files", &[], &[]),
        with("tools/vendor/run", &[], &[]),
    ];
    assert_eq!(
        recipe_breaches(&members),
        BTreeSet::from(
            [
                ("soc/b", "tools/vendor/run"),
                ("ip/c", "build/pins/artifacts"),
                ("ip/c", "host-os/process"),
            ]
            .map(|(from, to)| (from.to_owned(), to.to_owned()))
        )
    );
}

#[test]
fn no_normal_edge_reaches_an_image_or_a_program() {
    let found = forbidden_edges(&workspace_members(), image_or_program);
    let differences = deviation_differences(&found, NO_EDGE_ON_AN_IMAGE_OR_PROGRAM);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_espressif_family_depends_on_no_chip() {
    let found = forbidden_edges(
        &with_build_edges(workspace_members()),
        family_reaches_a_chip,
    );
    let differences = deviation_differences(&found, FAMILY_BELOW_THE_CHIPS);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn portable_depends_on_no_protocol_and_no_chip() {
    let found = forbidden_edges(&workspace_members(), portable_reaches_a_protocol_or_a_chip);
    let differences = deviation_differences(&found, PORTABLE_BELOW_THE_PROTOCOLS);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn the_edge_rules_see_optional_target_and_aliased_dependencies_and_judge_by_path() {
    let manifest = |dependencies: &str| -> BTreeSet<String> {
        let manifest: toml::Value = toml::from_str(dependencies).expect("manifest");
        let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
        normal_dependencies(&manifest, &workspace)
    };
    let members = [
        member(
            "ip/espressif/wifi-mac/receive-order",
            "oer-ip-espressif-wifi-mac-receive-order",
            Built::Library,
            &[],
        ),
        Member {
            dependencies: manifest(
                r#"
[dependencies]
hal = { package = "oer-soc-espressif-esp32s31-hal", version = "1", optional = true }
[target.'cfg(target_arch = "riscv32")'.dependencies]
app = { package = "oer-hil-probes-esp32s31-flash-reset", version = "1" }
[dev-dependencies]
tool = { package = "oer-tool-pins", version = "1" }
"#,
            ),
            ..member(
                "soc/espressif/family/platform/executor",
                "oer-soc-espressif-family-platform-executor",
                Built::Library,
                &[],
            )
        },
        member(
            "soc/espressif/esp32s31/hal",
            "oer-soc-espressif-esp32s31-hal",
            Built::Library,
            &[],
        ),
        member(
            "hil/probes/esp32s31-flash-reset",
            "oer-hil-probes-esp32s31-flash-reset",
            Built::Executable,
            &[],
        ),
        member("build/pins", "oer-tool-pins", Built::Executable, &[]),
        member(
            "build/image/build",
            "oer-build-image-build",
            Built::Library,
            &[],
        ),
        member(
            "build/image/checks",
            "oer-build-image-checks",
            Built::Library,
            &["oer-tool-pins", "oer-build-image-build"],
        ),
        member(
            "portable/time/values",
            "oer-portable-time-values",
            Built::Library,
            &[
                "oer-protocols-ieee80211-wire",
                "oer-soc-espressif-esp32s31-hal",
            ],
        ),
        member(
            "protocols/ieee80211/wire",
            "oer-protocols-ieee80211-wire",
            Built::Library,
            &[],
        ),
    ];
    let edge = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    assert_eq!(
        forbidden_edges(&members, image_or_program),
        BTreeSet::from([
            edge(
                "soc/espressif/family/platform/executor",
                "hil/probes/esp32s31-flash-reset"
            ),
            edge("build/image/checks", "build/pins"),
        ])
    );
    assert_eq!(
        forbidden_edges(&members, family_reaches_a_chip),
        BTreeSet::from([edge(
            "soc/espressif/family/platform/executor",
            "soc/espressif/esp32s31/hal"
        )])
    );
    assert_eq!(
        forbidden_edges(&members, portable_reaches_a_protocol_or_a_chip),
        BTreeSet::from([
            edge("portable/time/values", "protocols/ieee80211/wire"),
            edge("portable/time/values", "soc/espressif/esp32s31/hal"),
        ])
    );
}

#[test]
fn the_family_rule_sees_build_dependencies_and_ignores_dev_dependencies() {
    let manifest: toml::Value = toml::from_str(
        r#"
[dependencies]
port = { package = "oer-soc-espressif-family-contracts-platform", version = "1" }
[build-dependencies]
facts = { package = "oer-build-chip-facts", version = "1" }
[target.'cfg(unix)'.build-dependencies]
layout = { package = "oer-soc-espressif-esp32s31-platform-layout", version = "1", optional = true }
[dev-dependencies]
hal = { package = "oer-soc-espressif-esp32s31-hal", version = "1" }
"#,
    )
    .expect("manifest");
    let workspace: toml::Value = toml::from_str("[dependencies]").expect("workspace");
    let members = vec![
        Member {
            dependencies: normal_dependencies(&manifest, &workspace),
            build_dependencies: scoped_dependencies(&manifest, &workspace, "build-dependencies"),
            ..member(
                "soc/espressif/family/platform/runtime",
                "oer-soc-espressif-family-platform-runtime",
                Built::Library,
                &[],
            )
        },
        member(
            "soc/espressif/family/contracts/platform",
            "oer-soc-espressif-family-contracts-platform",
            Built::Library,
            &[],
        ),
        member(
            "build/chip/facts",
            "oer-build-chip-facts",
            Built::Library,
            &[],
        ),
        member(
            "soc/espressif/esp32s31/platform/layout",
            "oer-soc-espressif-esp32s31-platform-layout",
            Built::Library,
            &[],
        ),
        member(
            "soc/espressif/esp32s31/hal",
            "oer-soc-espressif-esp32s31-hal",
            Built::Library,
            &[],
        ),
    ];
    assert!(forbidden_edges(&members, family_reaches_a_chip).is_empty());
    assert_eq!(
        forbidden_edges(&with_build_edges(members), family_reaches_a_chip),
        BTreeSet::from([(
            "soc/espressif/family/platform/runtime".to_owned(),
            "soc/espressif/esp32s31/platform/layout".to_owned()
        )])
    );
}

#[test]
fn a_deviation_list_fails_on_a_new_edge_and_on_an_edge_that_is_gone() {
    let edge = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    let known: &[Deviation] = &[("a", "b", "a decision"), ("c", "d", "a decision")];
    assert!(
        deviation_differences(&BTreeSet::from([edge("a", "b"), edge("c", "d")]), known).is_empty()
    );
    assert_eq!(
        deviation_differences(&BTreeSet::from([edge("a", "b"), edge("e", "f")]), known),
        ["new: e -> f", "gone, drop the entry: c -> d"]
    );
}

/// Whether `role` is a testing package: a backend conformance suite, a
/// reference model or the radios of a test.
fn testing_role(role: Role) -> bool {
    matches!(
        role,
        Role::Protocol(ProtocolRole::Conformance | ProtocolRole::Model | ProtocolRole::Radios)
    )
}

/// The normal or build edges by which a package other than a testing
/// package reaches one; dev dependencies are outside `Member`. A tool may:
/// nothing of it reaches a product ([`product_reaches_a_tool`]).
fn testing_edges(members: &[Member], roles: &BTreeMap<String, Role>) -> BTreeSet<Edge> {
    members
        .iter()
        .filter(|member| {
            !role(&member.path).is_some_and(|role| testing_role(role) || role == Role::Tool)
        })
        .flat_map(|member| {
            member
                .dependencies
                .iter()
                .chain(&member.build_dependencies)
                .filter(|dependency| roles.get(*dependency).copied().is_some_and(testing_role))
                .map(|dependency| (member.path.clone(), dependency.clone()))
        })
        .collect()
}

#[test]
fn no_product_package_depends_on_a_conformance_suite_or_a_model() {
    let members = workspace_members();
    assert!(
        members
            .iter()
            .any(|member| member.path == "protocols/ieee80211/testing/conformance")
    );
    let edges = testing_edges(&members, &workspace_roles());
    assert!(edges.is_empty(), "{edges:?}");
}

#[test]
fn a_product_edge_to_a_testing_package_is_found_and_one_between_them_is_not() {
    let model = member(
        "protocols/ieee80211/testing/model",
        "oer-protocols-ieee80211-testing-model",
        Built::Library,
        &["oer-protocols-ieee80211-testing-conformance"],
    );
    let mut runtime = member(
        "protocols/ieee80211/runtime",
        "oer-protocols-ieee80211-runtime",
        Built::Library,
        &["oer-protocols-ieee80211-contracts-lower-mac"],
    );
    runtime
        .build_dependencies
        .insert("oer-protocols-ieee80211-testing-model".to_owned());
    let core = member(
        "protocols/ieee80211/core/upper-mac",
        "oer-protocols-ieee80211-core-upper-mac",
        Built::Library,
        &["oer-protocols-ieee80211-testing-conformance"],
    );
    let tool = member(
        "tools/test/passes/program",
        "oer-tools-test-passes-program",
        Built::Executable,
        &["oer-protocols-ieee80211-testing-model"],
    );
    let roles = BTreeMap::from([
        (
            "oer-protocols-ieee80211-testing-conformance".to_owned(),
            Role::Protocol(ProtocolRole::Conformance),
        ),
        (
            "oer-protocols-ieee80211-testing-model".to_owned(),
            Role::Protocol(ProtocolRole::Model),
        ),
        (
            "oer-protocols-ieee80211-contracts-lower-mac".to_owned(),
            Role::Protocol(ProtocolRole::Port),
        ),
    ]);
    assert_eq!(
        testing_edges(&[model, runtime, core, tool], &roles),
        [
            (
                "protocols/ieee80211/core/upper-mac",
                "oer-protocols-ieee80211-testing-conformance"
            ),
            (
                "protocols/ieee80211/runtime",
                "oer-protocols-ieee80211-testing-model"
            ),
        ]
        .map(|(path, dependency)| (path.to_owned(), dependency.to_owned()))
        .into()
    );
}
