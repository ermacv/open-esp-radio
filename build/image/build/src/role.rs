//! The program of an image's role: what is run on the computer to tell which of the image's
//! functions a frame needs (`oer_build_image_path`).
//!
//! An image names its role, and the SRAM that the path may have:
//!
//! ```toml
//! [package.metadata.open-radio]
//! path = { of = "station", sram = 10240 }
//! ```
//!
//! The program of a role is a binary of a package that says so in `[[package.metadata.passes]]`:
//! the roles that it `plays`, the cases that are their `path`, and by `runs-by` the package that
//! runs it, a host tool with one binary. The pipeline knows neither by name.
//! It compiles the program as an image, with the numbers of this image's radio, and links it by
//! the toolchain's linker, for it is none: nothing places it and nothing checks its stacks. Then
//! it starts
//!
//! ```text
//! <runs-by> path --elf <the program> --manifest <its package's> --program <its name> --to <file>
//! ```
//!
//! which builds nothing and writes the form of `oer_build_image_path`. A runner that fails ends
//! the build with what it said: an image that asks for a path has one.

use std::path::{Path, PathBuf};

use oer_build_image_checks::linker::path::Asked;
use oer_host_os_process::{Parent, Program};
use serde::Deserialize;
use serde_json::Value;

use crate::build_log::BuildLog;
use crate::instrumentation::Instrumentation;
use crate::target_features::TargetFeatures;
use crate::{Level, Result, cargo, compiler};

pub(crate) const KEY: &str = "path";
/// The file of the path in the image's output.
pub(crate) const PATH_FILE: &str = "role-path.json";

/// What an image's manifest asks for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Declared {
    /// The role, as its program says that it `plays` it.
    pub(crate) of: String,
    /// The octets of the SRAM that the path may have.
    pub(crate) sram: u32,
}

/// What `package` asks for, none where it says nothing.
///
/// # Errors
///
/// `path` is not of its form.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Option<Declared>> {
    declared
        .map(Declared::deserialize)
        .transpose()
        .map_err(|error| format!("{package}: `{KEY}`: {error}").into())
}

/// What the link of a program over the chip's port adds to the linker's own layout: the memory that the MAC reaches lies where it
/// lies on the chip, and what an image's layout names has a place. No case enters an interrupt's stack, and
/// no address is looked up in a table of code. No descriptor lies where the bits that the MAC keeps
/// of an address are nought, which it reads as none. Each has a segment of its own,
/// for between them and the program lie the registers.
const LAYOUT: &str = "SECTIONS {
  .dma.bss 0x2f001000 (NOLOAD) : AT(0x2f001000) { *(.dma.bss .dma.bss.*) }
  .passes.stacks 0x2f100000 (NOLOAD) : AT(0x2f100000) {
    __runtime_stack_hart0_guard_start = .;
    . += 4096;
    __runtime_stack_hart0_bottom = .;
    . += 4096;
    __runtime_isr_stack_hart0_bottom = .;
    . += 1024;
    __runtime_isr_stack_hart0_guard_end = .;
    . += 3072;
    __runtime_isr_stack_hart0_top = .;
    __runtime_isr_stack_hart1_bottom = .;
    . += 4096;
    __runtime_isr_stack_hart1_top = .;
    __runtime_code_spans = .;
    __texts_name = . + 64;
    . += 128;
  }
} INSERT AFTER .bss;
";

/// What lies behind the bus of a program.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Behind {
    /// The program reads and writes its own memory alone.
    Nothing,
    /// The models of the chip's devices.
    Devices,
}

/// Programs that one command of Cargo's builds together.
#[derive(Clone, Copy, Debug)]
pub struct Programs<'a> {
    pub package: &'a str,
    /// Binaries of the package, and the features that they ask for.
    pub names: &'a [&'a str],
    pub features: &'a [String],
    pub chip: &'a str,
    pub behind: Behind,
    /// The package of the image whose radio's numbers they have.
    pub image: Option<&'a str>,
}

/// The command that builds programs, and where it leaves them.
pub struct Command {
    command: Program,
    elfs: Vec<PathBuf>,
}

impl Command {
    /// The programs, once `run` has run the command, in the order of their names.
    ///
    /// # Errors
    ///
    /// As `run`.
    pub fn run<T, E>(
        mut self,
        run: impl FnOnce(&mut Program) -> core::result::Result<T, E>,
    ) -> core::result::Result<Vec<PathBuf>, E> {
        run(&mut self.command)?;
        Ok(self.elfs)
    }
}

impl Programs<'_> {
    /// The command that builds them from the checkout at `root`, whose `cargo metadata` is `workspace`: in a directory of the
    /// image whose numbers they have, for Cargo holds one for itself.
    ///
    /// # Errors
    ///
    /// The chip or the image is not there, or a file of the directory is not written.
    pub fn command(&self, parent: Parent, root: &Path, workspace: &Value) -> Result<Command> {
        let files = &oer_host_os_files::Host;
        let profile = crate::profile(files, root, self.chip)?;
        let target = oer_build_chip_profile::rust_target(files, root, self.chip)?;
        let policy = oer_build_chip_profile::policy::StackPolicy::load(
            files,
            &root.join(profile.stack_policy()),
        )?;
        // rustc calls a linker of the image's flavor as `-flavor gnu …`, which the image linker takes
        // and the toolchain's `rust-lld` does; `gcc-ld/ld.lld`, its wrapper, names the flavor itself.
        let wrapper = oer_build_repository_toolchain::lld(parent)?;
        let linker = wrapper
            .ancestors()
            .nth(2)
            .ok_or("the toolchain's LLD lies in no directory")?
            .join(format!("rust-lld{}", std::env::consts::EXE_SUFFIX));
        let cache = root
            .join("target/passes")
            .join(self.image.unwrap_or(self.package));
        let level = Level::Size.profile();
        let directory = cache.join(&target).join(level);
        let elfs: Vec<_> = self.names.iter().map(|name| directory.join(name)).collect();
        let mut own = Vec::new();
        if self.behind == Behind::Devices {
            let script = cache.join("devices.ld");
            std::fs::create_dir_all(&cache)?;
            // Cargo reads no script of the link: behind another one the programs are made anew, for they are not there.
            if std::fs::read_to_string(&script).ok().as_deref() != Some(LAYOUT) {
                for elf in elfs.iter().filter(|elf| elf.exists()) {
                    std::fs::remove_file(elf)?;
                }
                std::fs::write(&script, LAYOUT)?;
            }
            own.extend([
                "-C".to_owned(),
                format!("link-arg=-T{}", script.display()),
                // The runtime's own entry: nothing before it is there.
                "-C".to_owned(),
                "link-arg=--entry=runtime_main".to_owned(),
            ]);
        }
        let flags = compiler::rustflags(
            own,
            policy.max_move_bytes,
            &linker,
            &Instrumentation::default(),
            TargetFeatures::of(&profile.facts.isa, profile.facts.misaligned_access, &target)?,
        )?;
        let mut command = cargo::command(parent);
        command
            .current_dir(root)
            .args(["build", "--quiet", "--locked", "-p", self.package])
            .args(self.names.iter().flat_map(|name| ["--bin", name]))
            .args(["--features", &self.features.join(",")])
            .args(["--profile", level, "--target", &target])
            .env("CARGO_TARGET_DIR", &cache)
            // A user's Cargo may have one directory of what lies between for all targets, and that is held for one command too.
            .env("CARGO_BUILD_BUILD_DIR", &cache)
            .env("CARGO_INCREMENTAL", "0")
            // The pipeline's flags are unstable ones, and it enables them so.
            .env("RUSTC_BOOTSTRAP", "1")
            .env_remove("RUSTFLAGS")
            .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
        crate::manifest::hand_radio(&mut command, workspace, self.image)?;
        Ok(Command { command, elfs })
    }
}

/// What of a program's declaration its build and its run need; its runner reads the rest of it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
struct Entry {
    program: String,
    chip: String,
    bus: Behind,
    plays: Option<String>,
    #[serde(default)]
    path: Vec<String>,
    runs_by: Option<String>,
}

/// The program of an image's role, by what its package declares.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Role {
    program: String,
    package: String,
    manifest: PathBuf,
    features: Vec<String>,
    bus: Behind,
    /// The package that runs it, and the one binary of that.
    runs_by: [String; 2],
}

/// What is read of a package in `cargo metadata`.
#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    metadata: Metadata,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Metadata {
    passes: Vec<Entry>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
    #[serde(default, rename = "required-features")]
    required_features: Vec<String>,
}

impl Target {
    fn is_binary(&self, name: &str) -> bool {
        self.name == name && self.kind.iter().any(|kind| kind == "bin")
    }
}

/// The one binary of the package `name` among `packages`.
fn only_binary(packages: &[Value], name: &str) -> Result<String> {
    let named = |package: &&Value| package.get("name").and_then(Value::as_str) == Some(name);
    let package = packages
        .iter()
        .find(named)
        .ok_or_else(|| format!("`runs-by`: the workspace has no package {name}"))?;
    let targets = Vec::<Target>::deserialize(package.get("targets").unwrap_or(&Value::Null))?;
    let binaries: Vec<_> = targets.iter().filter(|of| of.is_binary(&of.name)).collect();
    match binaries.as_slice() {
        [one] => Ok(one.name.clone()),
        several => Err(format!("`runs-by`: {name} has {} binaries, not one", several.len()).into()),
    }
}

impl Role {
    /// The program that plays `role` on `chip` and names its path, among the packages of `workspace`.
    ///
    /// # Errors
    ///
    /// None does, or several; or it does not say who runs it.
    fn find(workspace: &Value, role: &str, chip: &str) -> Result<Self> {
        let packages = workspace
            .get("packages")
            .and_then(Value::as_array)
            .ok_or("the metadata of the workspace has no packages")?;
        let mut roles = Vec::new();
        let mut found = Vec::new();
        for package in packages {
            if package.pointer("/metadata/passes").is_none() {
                continue;
            }
            let package = Package::deserialize(package)?;
            for entry in &package.metadata.passes {
                let Some(plays) = &entry.plays else { continue };
                if entry.path.is_empty() || entry.chip != chip {
                    continue;
                }
                roles.push(format!("\"{plays}\""));
                if plays != role {
                    continue;
                }
                let target = package
                    .targets
                    .iter()
                    .find(|of| of.is_binary(&entry.program));
                let target = target
                    .ok_or_else(|| format!("{} has no binary {}", package.name, entry.program))?;
                let runs_by = entry.runs_by.as_deref();
                let runs_by = runs_by
                    .ok_or_else(|| format!("{} does not say what it `runs-by`", entry.program))?;
                found.push(Self {
                    program: entry.program.clone(),
                    package: package.name.clone(),
                    manifest: package.manifest_path.clone(),
                    features: target.required_features.clone(),
                    bus: entry.bus,
                    runs_by: [runs_by.to_owned(), only_binary(packages, runs_by)?],
                });
            }
        }
        match <[Self; 1]>::try_from(found) {
            Ok([one]) => Ok(one),
            Err(found) => Err(format!(
                "`{KEY}`: {} programs of {chip} play \"{role}\" and name their path; there are those of {}",
                found.len(),
                roles.join(", ")
            )
            .into()),
        }
    }

    /// The command that `runner` is started by for the program `elf`, which writes `to`.
    fn command(&self, runner: &Path, elf: &Path, to: &Path) -> Program {
        let mut command = Program::new(runner);
        command
            .arg("path")
            .arg("--elf")
            .arg(elf)
            .arg("--manifest")
            .arg(&self.manifest)
            .args(["--program", &self.program])
            .arg("--to")
            .arg(to);
        command
    }
}

/// What an image asks for, and the checkout's `cargo metadata`, whose packages have its role's program.
#[derive(Clone, Copy)]
pub(crate) struct InWorkspace<'a> {
    pub(crate) declared: &'a Declared,
    pub(crate) workspace: &'a Value,
}

/// An image whose path is asked for.
#[derive(Clone, Copy)]
pub(crate) struct Image<'a> {
    pub(crate) root: &'a Path,
    pub(crate) chip: &'a str,
    pub(crate) package: &'a str,
    pub(crate) output: &'a Path,
}

/// The path that `image` asks for by `asked`, told by its role's runner into the image's output. Each step is in `log` and a lap of `laps`.
///
/// # Errors
///
/// The role has no program, a build fails, or the runner does.
pub(crate) fn told(
    parent: Parent,
    image: Image<'_>,
    asked: InWorkspace<'_>,
    log: &BuildLog<'_>,
    laps: &mut oer_build_image_report::steps::Laps<'_>,
) -> Result<Asked> {
    let InWorkspace {
        declared,
        workspace,
    } = asked;
    let role = Role::find(workspace, &declared.of, image.chip)?;
    let programs = Programs {
        package: &role.package,
        names: &[&role.program],
        features: &role.features,
        chip: image.chip,
        behind: role.bus,
        image: Some(image.package),
    };
    cargo::ensure_fetched(parent, image.root)?;
    let slot = crate::exclusion::slot(&crate::host_build_root()?.join("tokens"))?;
    let elfs = programs
        .command(parent, image.root, workspace)?
        .run(|command| log.run(command, "the program of the image's role"))?;
    if let Some(line) = slot.release_beside().report("the role's program is built") {
        eprintln!("warning: {line}");
    }
    let elf = elfs.first().ok_or("a role has one program")?;
    laps.lap("the program of the role");
    let [package, binary] = &role.runs_by;
    let runner = compiler::build_host_tool(
        parent,
        image.root,
        &crate::linker_cache(image.root),
        package,
        binary,
    )?;
    laps.lap("the runner of the role's program");
    let digest = oer_build_image_path::form::digest(&std::fs::read(elf)?);
    let to = std::path::absolute(image.output.join(PATH_FILE))?;
    let mut command = role.command(&runner, elf, &to);
    command
        .current_dir(image.root)
        .stdout(oer_host_os_process::Stream::null());
    log.run(&mut command, "the path of the image's role")?;
    laps.lap("the path of the role");
    Ok(Asked {
        file: to,
        elf: digest,
        sram: declared.sram,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A workspace whose one package declares `passes`.
    fn workspace(passes: &Value) -> Value {
        json!({ "packages": [
            { "name": "other", "manifest_path": "/w/other/Cargo.toml", "metadata": null, "targets": [] },
            { "name": "has", "manifest_path": "/w/has/Cargo.toml", "metadata": { "passes": passes }, "targets": [
                { "name": "first", "kind": ["bin"], "required-features": ["one"] },
                { "name": "second", "kind": ["bin"] },
            ] },
            { "name": "who", "manifest_path": "/w/who/Cargo.toml", "targets": [
                { "name": "who", "kind": ["lib"] },
                { "name": "runs", "kind": ["bin"] },
            ] },
        ] })
    }

    fn program(name: &str, plays: &str) -> Value {
        json!({ "program": name, "chip": "c", "bus": "devices", "plays": plays, "path": ["a case"], "runs-by": "who" })
    }

    #[test]
    fn the_manifest_of_a_program_says_who_runs_it() {
        let role = Role::find(
            &workspace(&json!([program("first", "station")])),
            "station",
            "c",
        );
        let role = role.unwrap();
        assert_eq!(
            (role.runs_by.join(" ").as_str(), &role.features),
            ("who runs", &vec!["one".to_owned()])
        );
        let command = role.command(Path::new("/who"), Path::new("/e"), Path::new("/t"));
        let arguments: Vec<_> = command.get_args().map(|of| of.to_str().unwrap()).collect();
        assert_eq!(
            arguments.join(" "),
            "path --elf /e --manifest /w/has/Cargo.toml --program first --to /t"
        );
    }

    #[test]
    fn a_role_has_one_program_that_names_its_path_and_its_runner() {
        let find = |passes: Value, role: &str, chip: &str| {
            Role::find(&workspace(&passes), role, chip)
                .map(|role| role.program)
                .map_err(|error| error.to_string())
        };
        let two = || {
            json!([
                program("first", "station"),
                program("second", "access point")
            ])
        };
        assert_eq!(find(two(), "access point", "c").unwrap(), "second");
        let unknown = find(two(), "both", "c").unwrap_err();
        assert!(
            unknown.contains("\"station\", \"access point\""),
            "{unknown}"
        );
        assert!(find(two(), "station", "another").is_err());
        assert!(
            find(
                json!([program("first", "a"), program("second", "a")]),
                "a",
                "c"
            )
            .is_err()
        );
        let without = |key: &str| {
            let mut program = program("first", "a");
            program.as_object_mut().unwrap().remove(key);
            find(json!([program]), "a", "c")
        };
        assert!(without("path").is_err());
        // Who runs it is a package of the workspace with one binary.
        for runner in ["nobody", "has", "other"] {
            let mut program = program("first", "a");
            program["runs-by"] = json!(runner);
            assert!(find(json!([program]), "a", "c").is_err(), "{runner}");
        }
        assert!(without("runs-by").unwrap_err().contains("`runs-by`"));
    }

    #[test]
    fn an_image_asks_for_a_role_and_the_octets_of_its_path() {
        let asked = read("image", Some(&json!({ "of": "station", "sram": 0 }))).unwrap();
        assert_eq!(
            asked.map(|asked| (asked.of, asked.sram)),
            Some(("station".to_owned(), 0))
        );
        assert!(read("image", None).unwrap().is_none());
        assert!(read("image", Some(&json!({ "of": "station" }))).is_err());
        assert!(
            read(
                "image",
                Some(&json!({ "of": "station", "sram": 0, "case": "" }))
            )
            .is_err()
        );
    }
}
