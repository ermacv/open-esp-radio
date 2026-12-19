//! What the checks crate's toolchain tests share: the build directory of
//! this process, which its drop removes, the memfds a program reads its
//! inputs by, and the checkout's root, where every program starts, so
//! `rust-toolchain.toml` pins rustc as it pins Cargo's.

#![allow(
    dead_code,
    reason = "each test binary that includes this module uses the parts it needs"
)]

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

/// The checkout's root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// What a build's drop does with its directory when its test fails.
#[derive(Clone, Copy)]
pub enum OnFailure {
    /// The directory goes, as when the test passes.
    Remove,
    /// The directory stays, so that its output can be copied over a
    /// committed fixture; the next process of this number empties it.
    Keep,
}

/// This process's own build directory `<name>-<pid>` below the one Cargo
/// gives this package's integration tests, which its drop removes.
pub struct Build {
    directory: PathBuf,
    on_failure: OnFailure,
}

impl Build {
    /// The build `name`, emptied first: a directory of this name is left by
    /// an ended process whose process number this one has now.
    pub fn new(name: &str, on_failure: OnFailure) -> Self {
        let directory =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
        }
        Self {
            directory,
            on_failure,
        }
    }

    /// The directory of the case `name`, made.
    pub fn case(&self, name: &str) -> PathBuf {
        let directory = self.directory.join(name);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        let panicking = std::thread::panicking();
        if panicking && matches!(self.on_failure, OnFailure::Keep) {
            return;
        }
        if let Err(error) = std::fs::remove_dir_all(&self.directory)
            && error.kind() != std::io::ErrorKind::NotFound
            && !panicking
        {
            panic!("remove {}: {error}", self.directory.display());
        }
    }
}

/// `bytes` held in memory, and the path a program reads them by:
/// `/proc/<this process>/fd/<n>`. The descriptor closes on exec; it lives
/// while the returned file does.
pub fn held(name: &str, bytes: &[u8]) -> (std::fs::File, String) {
    use std::os::fd::AsRawFd as _;
    let mut memory = std::fs::File::from(
        rustix::fs::memfd_create(name, rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    memory.write_all(bytes).unwrap();
    let path = format!("/proc/{}/fd/{}", std::process::id(), memory.as_raw_fd());
    (memory, path)
}

/// A runtime's link held in memory: its entry script, whose parts it
/// includes by name are held here too and included by their paths.
pub struct HeldLink {
    _parts: Vec<std::fs::File>,
    /// The entry script's path.
    pub entry: String,
}

/// The S31's runtime link of `facts` with `harts` harts, as
/// `cargo registers generate` renders it, with the image's part of hot
/// level `hot` and the link's part of `data`
/// (`oer_tools_chip_render::parts`).
pub fn runtime_link(
    facts: &oer_tools_chip_facts::Facts,
    harts: u32,
    hot: u8,
    data: &oer_tools_chip_render::parts::LinkData,
) -> HeldLink {
    use oer_tools_chip_render::{StagedLayout, parts, script};
    let (mut layout, files) = StagedLayout::tracked("esp32s31").unwrap();
    let memory = facts.memory.as_ref().unwrap();
    layout.sram = memory.sram;
    let mut vectors = oer_tools_chip_facts::Vectors::of(facts).unwrap();
    vectors.harts = harts;
    vectors.boot_hart = 0;
    let rows = oer_tools_chip_facts::sections::family().unwrap();
    let (module_file, _) = oer_tools_chip_render::link::module_layer(&files).unwrap();
    let scripts = script::scripts(&script::Chip {
        facts,
        layout: &layout,
        rows: &rows,
        vectors: &vectors,
        dma: None,
        module_file,
    })
    .unwrap();
    let mut entry = scripts.runtime;
    let mut held_parts = Vec::new();
    for (name, text) in [
        (
            "oer-staged-runtime-vectors.x",
            oer_tools_chip_render::vectors::linker_defaults(&vectors, &rows.link.symbols),
        ),
        ("module.x", scripts.module),
        (parts::IMAGE, parts::image(facts, &rows, hot).unwrap()),
        (parts::LINK, parts::link(facts, &rows, data).unwrap()),
    ] {
        let include = format!("INCLUDE \"{name}\"\n");
        assert_eq!(entry.matches(&include).count(), 1, "{name}");
        let (file, path) = held(name, text.as_bytes());
        entry = entry.replace(&include, &format!("INCLUDE \"{path}\"\n"));
        held_parts.push(file);
    }
    let (file, path) = held("runtime", entry.as_bytes());
    held_parts.push(file);
    HeldLink {
        _parts: held_parts,
        entry: path,
    }
}

/// One hart's stacks of a test's link, each value from the test.
pub fn hart_stacks(
    hart: u32,
    interrupt: u32,
    task: u32,
    interrupt_guard: u32,
    task_guard: u32,
) -> oer_tools_chip_render::parts::HartStacks {
    use oer_tools_chip_render::parts::{Datum, HartStacks, Source};
    let datum = |value| Datum {
        value,
        source: Source::new("a test's allocation", "the test"),
    };
    HartStacks {
        hart,
        task: datum(task),
        interrupt: datum(interrupt),
        task_guard: datum(task_guard),
        interrupt_guard: datum(interrupt_guard),
        interrupt_from_bound: None,
    }
}
