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
    if let Some(kept) = &plan.kept {
        crate::init::write_private(kept, &text)?;
        println!("kept the schema 1 file as {}", kept.display());
    }
    crate::init::write_private(output, &plan.converted)?;
    for note in &plan.notes {
        println!("{note}");
    }
    println!("wrote the schema 2 stand file {}", output.display());
    Ok(())
}

/// What a rewrite writes, in this order: the schema 1 file where it is
/// kept, then the schema 2 file at its output.
#[derive(Debug, Eq, PartialEq)]
struct Plan {
    /// Where the schema 1 file is kept: beside it, for an in-place rewrite.
    kept: Option<PathBuf>,
    /// The schema 2 stand file.
    converted: String,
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
    Ok(Plan {
        kept: (output == path).then(|| schema_1_copy(path)),
        converted: converted.text,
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
        assert_eq!(
            in_place.kept,
            Some(PathBuf::from("/config/stand.toml.schema-1"))
        );
        let stand = oer_tools_lab_model::Stand::parse(&in_place.converted).unwrap();
        assert_eq!(stand.router.unwrap().channels, [13]);
        // Elsewhere: the schema 1 file stays where it is, untouched.
        let elsewhere = plan(path, Path::new("/config/stand-2.toml"), SCHEMA_1).unwrap();
        assert_eq!(elsewhere.kept, None);
        assert_eq!(elsewhere.converted, in_place.converted);
    }

    #[test]
    fn a_text_that_is_no_schema_1_stand_file_plans_no_write() {
        let path = Path::new("/config/stand.toml");
        assert!(plan(path, path, "schema = 2\n").is_err());
    }
}
