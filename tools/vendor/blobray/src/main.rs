//! `cargo blobray`: Blobray's command line ([`oer_tools_analysis_cli::door`])
//! over this repository's inputs. It has the general command's grammar and
//! output. What it adds is the binding: an input is `ROLE=PATH` or
//! `ROLE=pin:CHIP/ID`, the pinned artifact `ID` of `CHIP`, fetched and
//! verified, and read by the set its record names where it declares none. A file of the pins' store is named by its pin, never by its
//! path.
#![expect(
    clippy::print_stderr,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

use oer_tools_analysis_cli::door::{Binding, Files, Input, Inputs};
use oer_tools_analysis_riscv_model::{Error, ErrorCode, Result};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::ExitCode,
};

mod chip_facts;

fn main() -> oer_tools_os_process::stub::Role<ExitCode> {
    // The heap's limit, first: a program the stub starts runs without it.
    if let Err(error) =
        oer_tools_os_process::heap::limit(oer_tools_os_process::heap::TOOL_DATA_BYTES)
    {
        eprintln!("error: the heap's limit: {error}");
        return oer_tools_os_process::stub::Role::Tool(ExitCode::FAILURE);
    }
    oer_tools_os_process::route(|parent| {
        let args: Vec<_> = std::env::args_os().collect();
        oer_tools_analysis_cli::door::blobray(&args, &mut HostInputs { parent })
    })
}

/// What one `--input` names: a file, or a pinned artifact.
#[derive(Clone, Debug, PartialEq)]
struct Pinned {
    role: String,
    location: Location,
}

/// Where a binding's file lies.
#[derive(Clone, Debug, PartialEq)]
enum Location {
    /// A path the caller gives.
    Path(PathBuf),
    /// The pinned artifact `id` of `chip`.
    Pin { chip: String, id: String },
}

impl Binding for Pinned {
    const FORMS: &'static str = "ROLE=PATH or ROLE=pin:CHIP/ID";

    /// `pin:CHIP/ID` for the pinned artifact `ID` of `CHIP`; any other
    /// value is a path.
    fn parse(role: String, value: &OsStr) -> std::result::Result<Self, String> {
        use std::os::unix::ffi::OsStrExt;
        let location = match value.as_bytes().strip_prefix(b"pin:") {
            Some(pin) => {
                let pin =
                    std::str::from_utf8(pin).map_err(|_| String::from("pin must be UTF-8"))?;
                let (chip, id) = pin
                    .split_once('/')
                    .ok_or_else(|| String::from("expected pin:CHIP/ID"))?;
                Location::Pin {
                    chip: chip.to_owned(),
                    id: id.to_owned(),
                }
            }
            None => Location::Path(PathBuf::from(value)),
        };
        Ok(Self { role, location })
    }
}

/// The host's files, and the pins' store whose pins are fetched under
/// `parent`; held by no test.
struct HostInputs {
    parent: oer_tools_os_process::Parent,
}

impl Files for HostInputs {
    fn read(&mut self, path: &Path) -> Result<Vec<u8>> {
        std::fs::read(path).map_err(io_error)
    }
}

impl Inputs<Pinned> for HostInputs {
    /// A pin fetched and verified against its SHA-256, read by the set its
    /// record names where it declares none; a path that does not lie in the
    /// pins' store, which a pinned artifact is read by its pin instead.
    fn resolve(&mut self, Pinned { role, location }: Pinned) -> Result<Input> {
        let (path, isa) = match location {
            Location::Pin { chip, id } => {
                let root = root()?;
                chip_facts::check(&oer_tools_os_durable::Host, &root, &chip)?;
                let path = oer_tools_pins_artifacts::artifacts::ensure(
                    self.parent,
                    &oer_tools_os_durable::Host,
                    &root,
                    &chip,
                    &id,
                )
                .map_err(|error| invalid(&format!("pin {chip}/{id}: {error}")))?;
                let isa = oer_tools_pins_artifacts::Manifest::load(&root, &chip)
                    .and_then(|manifest| Ok(manifest.artifact(&id)?.isa.clone()))
                    .map_err(|error| invalid(&format!("pin {chip}/{id}: {error}")))?;
                (path, isa)
            }
            Location::Path(path) => {
                refuse_store_path(&path)?;
                (path, None)
            }
        };
        Ok(Input { role, path, isa })
    }
}

/// The repository this tool runs in, whose pins name the pinned artifacts.
fn root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .map_err(io_error)
}

/// Refuse `path` when it lies in the pins' store: a pinned artifact is
/// read by its pin, which verifies it.
fn refuse_store_path(path: &Path) -> Result<()> {
    let store = oer_tools_pins_artifacts::artifacts::store()
        .map_err(|error| invalid(&format!("the pins' store: {error}")))?;
    refuse_inside(
        &oer_tools_os_durable::Host,
        path,
        &[&store, &root()?.join("target/vendor")],
    )
}

/// Refuse `path` when it resolves in `fs` below one of `stores`.
fn refuse_inside(
    fs: &dyn oer_tools_os_durable::FileSystem,
    path: &Path,
    stores: &[&Path],
) -> Result<()> {
    let Ok(resolved) = fs.canonicalize(path) else {
        return Ok(());
    };
    if stores.iter().any(|store| {
        fs.canonicalize(store)
            .is_ok_and(|store| resolved.starts_with(store))
    }) {
        return Err(invalid(&format!(
            "{} is a pinned artifact: name it by its pin, ROLE=pin:CHIP/ID",
            path.display()
        )));
    }
    Ok(())
}

fn io_error(e: std::io::Error) -> Error {
    oer_tools_analysis_riscv_model::storage_io(e)
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::InvalidRequest, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_into_the_pins_store_is_refused_and_others_pass() {
        let fs = oer_tools_os_durable::Memory::new();
        let store = Path::new("/cache/vendor");
        let pinned = store.join("libphy.a");
        let own = Path::new("/work/image.elf");
        fs.put(&pinned, b"x").unwrap();
        fs.put(own, b"x").unwrap();
        fs.symlink(store, Path::new("/checkout/target/vendor"))
            .unwrap();
        let error = refuse_inside(&fs, &pinned, &[store]).unwrap_err();
        assert!(error.to_string().contains("ROLE=pin:CHIP/ID"), "{error}");
        // A path through a link into the store is the store's.
        let linked = Path::new("/checkout/target/vendor/libphy.a");
        refuse_inside(&fs, linked, &[store]).unwrap_err();
        refuse_inside(&fs, own, &[store]).unwrap();
        // A path that names nothing is the reader's to refuse.
        refuse_inside(&fs, Path::new("/work/none.elf"), &[store]).unwrap();
    }

    #[test]
    fn a_pin_names_its_chip_and_id() {
        let parse = |value: &str| Pinned::parse("lib".into(), OsStr::new(value));
        let error = parse("pin:libphy").unwrap_err();
        assert!(error.contains("pin:CHIP/ID"), "{error}");
        assert_eq!(
            parse("pin:esp32s31/libphy").unwrap(),
            Pinned {
                role: "lib".into(),
                location: Location::Pin {
                    chip: "esp32s31".into(),
                    id: "libphy".into()
                }
            }
        );
        assert_eq!(
            parse("a=b.elf").unwrap(),
            Pinned {
                role: "lib".into(),
                location: Location::Path("a=b.elf".into())
            }
        );
    }
}
