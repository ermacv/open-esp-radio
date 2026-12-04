// The fixtures the stack analysis' unit tests read (`README.md`): each a
// program the pinned toolchain built from the sources beside its
// `fixture.elf`, as `tests/fixtures.rs` rebuilds it. Included by the
// unit tests (`src/tests.rs`) and by that test.

/// How a fixture is built from its sources.
pub(crate) enum Build {
    /// `main.rs`, a `no_std` program with an `_start`, compiled and linked
    /// for RV32 at `optimization`, with `link`'s extra linker arguments.
    Program {
        optimization: &'static str,
        link: &'static [&'static str],
    },
    /// `shared.rs`, the library crate `library` at `debuginfo`, and
    /// `main.rs`, the program `program` linked against it, with several
    /// codegen units each.
    Library {
        debuginfo: &'static str,
        library: &'static str,
        program: &'static str,
    },
    /// `main.ll`, LLVM IR compiled by the pinned `llc` with frame records
    /// and linked by the pinned LLD with `entry` as the entry.
    Ir { entry: &'static str },
}

/// One fixture: its directory's name, how it is built, the debug sections
/// its tests read (every other one is stripped), its sources and its
/// committed bytes.
pub(crate) struct Fixture {
    pub(crate) name: &'static str,
    pub(crate) build: Build,
    pub(crate) debug: &'static [&'static str],
    pub(crate) sources: &'static [(&'static str, &'static str)],
    pub(crate) elf: &'static [u8],
}

macro_rules! fixture {
    ($name:literal, $build:expr, $debug:expr, [$($source:literal),*]) => {
        Fixture {
            name: $name,
            build: $build,
            debug: $debug,
            sources: &[$(($source, include_str!(concat!($name, "/", $source)))),*],
            elf: include_bytes!(concat!($name, "/fixture.elf")),
        }
    };
}

pub(crate) const FIXTURES: &[Fixture] = &[
    fixture!(
        "audit-global",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "audit-global-addend",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "audit-global-marker-8",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "audit-global-signature-cast",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "audit-global-unknown-write",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_loc",
            ".debug_ranges"
        ],
        ["main.rs"]
    ),
    fixture!(
        "audit-merged-symbols",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "audit-missing-parameter-type",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info"],
        ["main.rs"]
    ),
    fixture!(
        "audit-program",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_loc",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "clone-outside-vtable-function",
        Build::Program {
            optimization: "s",
            link: &["--undefined=keep_clone"]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "clone-outside-vtable-pointer",
        Build::Program {
            optimization: "s",
            link: &["--undefined=keep_clone"]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "dynamic-frame",
        Build::Ir { entry: "dynamic" },
        &[],
        ["main.ll"]
    ),
    fixture!(
        "executor-inlined",
        Build::Library {
            debuginfo: "2",
            library: "oer_chips_family_platform_executor",
            program: "image"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "executor-marked",
        Build::Library {
            debuginfo: "2",
            library: "oer_chips_family_platform_executor",
            program: "image"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "executor-renamed",
        Build::Library {
            debuginfo: "2",
            library: "oer_chips_family_platform_executor",
            program: "image"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "executor-taken",
        Build::Library {
            debuginfo: "2",
            library: "oer_chips_family_platform_executor",
            program: "image"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "executor-unmarked",
        Build::Library {
            debuginfo: "2",
            library: "oer_chips_family_platform_executor",
            program: "image"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "extracted-wake-two-tails",
        Build::Program {
            optimization: "3",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_loc",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "hook",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges"
        ],
        ["main.rs"]
    ),
    fixture!(
        "hook-exposed-callee",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges"
        ],
        ["main.rs"]
    ),
    fixture!(
        "limited-library",
        Build::Library {
            debuginfo: "limited",
            library: "shared",
            program: "main"
        },
        &[".debug_abbrev", ".debug_info", ".debug_line"],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "merged",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line"],
        ["main.rs"]
    ),
    fixture!(
        "merged-two-vtables",
        Build::Program {
            optimization: "s",
            link: &["--undefined=keep_other"]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_loc",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-another-use",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-bypass-low",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-bypass-store",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-dead-value",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-label-identity",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-marker-8",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-moved-base",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-overwritten",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-program",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-store-low",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pcrel-unknown-store",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_loc"],
        ["main.rs"]
    ),
    fixture!(
        "pre-823-merged-slots",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_loc",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "realigned-frame",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[],
        ["main.rs"]
    ),
    fixture!(
        "second-vtable-keep",
        Build::Program {
            optimization: "s",
            link: &["--undefined=keep"]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "second-vtable-keep-other",
        Build::Program {
            optimization: "s",
            link: &["--undefined=keep_other"]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "shared-library",
        Build::Library {
            debuginfo: "2",
            library: "shared",
            program: "main"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "tail-merged-wakes",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_loc",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "typed-and-untyped-vtables",
        Build::Library {
            debuginfo: "line-tables-only",
            library: "shared",
            program: "main"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "untyped-clone-heading",
        Build::Library {
            debuginfo: "line-tables-only",
            library: "shared",
            program: "main"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "untyped-row",
        Build::Library {
            debuginfo: "line-tables-only",
            library: "shared",
            program: "main"
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["shared.rs", "main.rs"]
    ),
    fixture!(
        "vtable-without-layout",
        Build::Program {
            optimization: "s",
            link: &["--undefined=keep_slot"]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "waker",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "writable-vtable",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "writable-vtable-second",
        Build::Program {
            optimization: "s",
            link: &["--undefined=keep_other"]
        },
        &[
            ".debug_abbrev",
            ".debug_info",
            ".debug_line",
            ".debug_ranges",
            ".debug_str"
        ],
        ["main.rs"]
    ),
    fixture!(
        "writer",
        Build::Program {
            optimization: "s",
            link: &[]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_str"],
        ["main.rs"]
    ),
    fixture!(
        "writer-compressed",
        Build::Program {
            optimization: "s",
            link: &["--compress-debug-sections=zlib"]
        },
        &[".debug_abbrev", ".debug_info", ".debug_line", ".debug_str"],
        ["main.rs"]
    ),
];
