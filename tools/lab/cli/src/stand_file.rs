//! `cargo stand stand-file convert`: the one rewrite of a schema 1 stand
//! file to schema 2 (`oer_tools_lab_model::convert`). The stand file holds
//! credentials: the result is written private (mode 0600), never printed,
//! and an in-place rewrite keeps the schema 1 file beside it.

use std::path::{Path, PathBuf};

use crate::Result;

/// Where an in-place rewrite keeps the schema 1 file.
pub(crate) fn schema_1_copy(path: &Path) -> PathBuf {
    path.with_extension("toml.schema-1")
}

/// Rewrite the schema 1 stand file at `path` to schema 2 at `output`; when
/// `output` is `path`, the schema 1 file is kept beside it first.
pub(crate) fn convert(path: &Path, output: &Path) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("read stand file {}: {error}", path.display()))?;
    let plan = plan(path, output, &text)?;
    for (file, text) in &plan.writes {
        crate::init::write_private(file, text)?;
        if file != output {
            println!("kept the schema 1 file as {}", file.display());
        }
    }
    for note in &plan.notes {
        println!("{note}");
    }
    println!("wrote the schema 2 stand file {}", output.display());
    Ok(())
}

/// What a rewrite writes and tells its user.
#[derive(Debug, Eq, PartialEq)]
struct Plan {
    /// Each file and its text, in the order they are written: for an
    /// in-place rewrite the schema 1 file is kept beside it first, so the
    /// stand file is replaced only once its copy is there.
    writes: Vec<(PathBuf, String)>,
    /// What the conversion tells its user.
    notes: Vec<String>,
}

/// The rewrite of the schema 1 stand file at `path`, holding `text`, to
/// `output`: refused for a text that converts to no stand file this build
/// reads.
fn plan(path: &Path, output: &Path, text: &str) -> Result<Plan> {
    let converted = oer_tools_lab_model::convert::from_schema_1(text)?;
    // What it writes is a stand file this build reads.
    oer_tools_lab_model::Stand::parse(&converted.text)?.validate()?;
    let mut writes = Vec::new();
    if output == path {
        writes.push((schema_1_copy(path), text.to_owned()));
    }
    writes.push((output.to_owned(), converted.text));
    Ok(Plan {
        writes,
        notes: converted.notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA_1: &str = "schema = 1\n[station_fixture]\nkind = \"open-wrt\"\nradio = \"radio0\"\n\
        ap_section = \"ap\"\nssh_target = \"made-up\"\nwireless_interface = \"phy0-ap0\"\n\
        channel = 13\n";

    #[test]
    fn an_in_place_rewrite_keeps_the_schema_1_file_first() {
        let path = Path::new("/config/stand.toml");
        let in_place = plan(path, path, SCHEMA_1).unwrap();
        let [(kept, schema_1), (written, converted)] = in_place.writes.as_slice() else {
            panic!("{:?}", in_place.writes);
        };
        assert_eq!(kept, Path::new("/config/stand.toml.schema-1"));
        assert_eq!(schema_1, SCHEMA_1);
        assert_eq!(written, path);
        let stand = oer_tools_lab_model::Stand::parse(converted).unwrap();
        assert_eq!(stand.router.unwrap().channels, [13]);
        // Elsewhere: the schema 1 file stays where it is, untouched.
        let output = Path::new("/config/stand-2.toml");
        let elsewhere = plan(path, output, SCHEMA_1).unwrap();
        assert_eq!(elsewhere.writes, [(output.to_owned(), converted.clone())]);
    }

    #[test]
    fn a_text_that_is_no_schema_1_stand_file_plans_no_write() {
        let path = Path::new("/config/stand.toml");
        assert!(plan(path, path, "schema = 2\n").is_err());
    }
}
