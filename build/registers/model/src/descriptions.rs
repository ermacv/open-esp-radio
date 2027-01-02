//! The prose of a chip's register model: every `description` its model and
//! evidence files carry, at any depth. Provenance cites the vendor functions
//! these texts name, so the register model owns which files they come from.

use std::path::{Path, PathBuf};

use oer_host_os_files::{FileSystem, Kind};

use crate::{Error, Result};

/// The files and directories of `chip`'s register model whose descriptions
/// cite vendor code, relative to the repository root: the evidence sources,
/// the block types, the memory layouts and the chip's shared definitions.
/// The facts of the units its root names are its too ([`descriptions`]).
fn description_paths(chip: &str) -> Vec<PathBuf> {
    vec![
        PathBuf::from(format!("soc/espressif/{chip}/registers/evidence")),
        PathBuf::from(format!("soc/espressif/{chip}/registers/types")),
        PathBuf::from(format!("soc/espressif/{chip}/registers/layouts")),
        PathBuf::from(format!("soc/espressif/{chip}/registers/dictionaries.toml")),
    ]
}

/// The facts of the units `chip`'s root names, relative to the repository
/// root; none for a chip without a root.
fn unit_facts(fs: &dyn FileSystem, root: &Path, chip: &str) -> Result<Vec<PathBuf>> {
    let path = root.join(format!("soc/espressif/{chip}/registers/chip.toml"));
    if !is(fs, &path, Kind::File) {
        return Ok(Vec::new());
    }
    let document = crate::read_text(fs, &path)?
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| Error::manifest("chip root", &path, error))?;
    Ok(document
        .get("units")
        .and_then(toml_edit::Item::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml_edit::Value::as_str)
        .map(|unit| Path::new(unit).join("facts"))
        .collect())
}

/// One description of the register model or of a unit's facts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Description {
    /// Its file, relative to the repository's root.
    pub file: PathBuf,
    /// The `id` beside it: a source has one.
    pub id: Option<String>,
    pub text: String,
    /// The ids of the sources beside it, on which it stands.
    pub sources: Vec<String>,
}

/// Every `description` string of the TOML files at or below `chip`'s
/// register model's paths and its units' facts that exist, in path order, with what
/// stands beside it, in `fs`.
pub fn descriptions(fs: &dyn FileSystem, root: &Path, chip: &str) -> Result<Vec<Description>> {
    let mut texts = Vec::new();
    for path in description_paths(chip)
        .into_iter()
        .chain(unit_facts(fs, root, chip)?)
    {
        let path = root.join(path);
        let mut files = Vec::new();
        if is(fs, &path, Kind::File) {
            files.push(path);
        } else {
            toml_files(fs, &path, &mut files)?;
        }
        files.sort();
        for file in files {
            let text = crate::read_text(fs, &file)?;
            let document = text
                .parse::<toml_edit::DocumentMut>()
                .map_err(|error| Error::manifest("register model file", &file, error))?;
            let mut found = Vec::new();
            item_descriptions(document.as_item(), &mut found);
            let relative = file.strip_prefix(root).unwrap_or(&file).to_path_buf();
            texts.extend(found.into_iter().map(|found| Description {
                file: relative.clone(),
                ..found
            }));
        }
    }
    Ok(texts)
}

/// Whether `path` in `fs` is of `kind` through a link, as `Path::is_file`
/// and `Path::is_dir` answer: a path that cannot be asked is not.
fn is(fs: &dyn FileSystem, path: &Path, kind: Kind) -> bool {
    fs.metadata(path)
        .is_ok_and(|metadata| metadata.kind == kind)
}

fn toml_files(fs: &dyn FileSystem, directory: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for name in fs.read_dir(directory)? {
        let path = directory.join(name);
        if is(fs, &path, Kind::Directory) {
            toml_files(fs, &path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("toml") {
            out.push(path);
        }
    }
    Ok(())
}

/// The description of one table, by its values, if it has one.
fn of_table<'t>(value: impl Fn(&str) -> Option<&'t toml_edit::Value>) -> Option<Description> {
    let text = value("description")?.as_str()?.to_owned();
    let words = value("sources").and_then(toml_edit::Value::as_array);
    Some(Description {
        file: PathBuf::new(),
        id: value("id")
            .and_then(toml_edit::Value::as_str)
            .map(str::to_owned),
        text,
        sources: words
            .into_iter()
            .flatten()
            .filter_map(toml_edit::Value::as_str)
            .map(str::to_owned)
            .collect(),
    })
}

fn table_descriptions(table: &toml_edit::Table, out: &mut Vec<Description>) {
    out.extend(of_table(|key| table.get(key)?.as_value()));
    for (_, item) in table.iter() {
        item_descriptions(item, out);
    }
}

fn item_descriptions(item: &toml_edit::Item, out: &mut Vec<Description>) {
    match item {
        toml_edit::Item::Table(table) => table_descriptions(table, out),
        toml_edit::Item::ArrayOfTables(tables) => {
            for table in tables.iter() {
                table_descriptions(table, out);
            }
        }
        toml_edit::Item::Value(value) => value_descriptions(value, out),
        toml_edit::Item::None => {}
    }
}

fn value_descriptions(value: &toml_edit::Value, out: &mut Vec<Description>) {
    match value {
        toml_edit::Value::InlineTable(table) => {
            out.extend(of_table(|key| table.get(key)));
            for (_, value) in table.iter() {
                value_descriptions(value, out);
            }
        }
        toml_edit::Value::Array(values) => {
            for value in values.iter() {
                value_descriptions(value, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_are_found_at_any_depth_and_names_are_not() {
        let fs = oer_host_os_files::Memory::new();
        let root = Path::new("/repository");
        let model = root.join("soc/espressif/chip/registers/types/radio");
        fs.put(
            &model.join("a.toml"),
            b"[[sources]]\ndescription = \"complete bt_bb_v2_init_cmplx\"\n\
             [[peripherals.registers]]\n\
             [peripherals.registers.register]\nname = \"rcGetRate\"\n\
             [[peripherals.registers.register.fields]]\n\
             description = \"bt_bb_rx_dpo_set replaces this field\"\n\
             values = [{ name = \"on\", description = \"inline phy_enable\", sources = [\"x\"] }]\n",
        )
        .unwrap();
        // A file of another kind than TOML holds no description.
        fs.put(&model.join("notes.txt"), b"description = \"not read\"\n")
            .unwrap();
        fs.create_dir(&root.join("soc/espressif/chip/registers/layouts"))
            .unwrap();
        fs.put(
            &root.join("soc/espressif/chip/registers/evidence/e.toml"),
            b"[[source]]\nid = \"x\"\ndescription = \"libpp[pm.o]::pm_on\"\n",
        )
        .unwrap();
        fs.put(
            &root.join("soc/espressif/chip/registers/dictionaries.toml"),
            b"[[flags]]\nname = \"MAP\"\ndescription = \"BIT(PMU_HP_ICG_MODEM_CODE_SLEEP)\"\n",
        )
        .unwrap();
        fs.put(
            &root.join("soc/espressif/chip/registers/chip.toml"),
            b"units = [\"ip/vendor/unit\"]\n",
        )
        .unwrap();
        for unit in ["unit", "another"] {
            fs.put(
                &root.join(format!("ip/vendor/{unit}/facts/type.toml")),
                b"[type]\ndescription = \"a unit of rom_i2c_writeReg\"\n",
            )
            .unwrap();
        }
        let unit = PathBuf::from("ip/vendor/unit/facts/type.toml");
        let model = PathBuf::from("soc/espressif/chip/registers/types/radio/a.toml");
        let evidence = PathBuf::from("soc/espressif/chip/registers/evidence/e.toml");
        let definitions = PathBuf::from("soc/espressif/chip/registers/dictionaries.toml");
        let found: Vec<_> = descriptions(&fs, root, "chip")
            .unwrap()
            .into_iter()
            .map(|found| (found.file, found.text, found.id, found.sources))
            .collect();
        let plain = |file: &PathBuf, text: &str| (file.clone(), text.to_owned(), None, vec![]);
        assert_eq!(
            found,
            [
                (
                    evidence,
                    "libpp[pm.o]::pm_on".to_owned(),
                    Some("x".to_owned()),
                    vec![]
                ),
                plain(&model, "complete bt_bb_v2_init_cmplx"),
                plain(&model, "bt_bb_rx_dpo_set replaces this field"),
                (
                    model.clone(),
                    "inline phy_enable".to_owned(),
                    None,
                    vec!["x".to_owned()]
                ),
                plain(&definitions, "BIT(PMU_HP_ICG_MODEM_CODE_SLEEP)"),
                plain(&unit, "a unit of rom_i2c_writeReg"),
            ]
        );
    }
}
