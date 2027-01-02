//! What an application package declares under its
//! `[package.metadata.open-radio]`, read from `cargo metadata`.
//!
//! [`Manifest`] is all of it, read once a build: each part in the type of the module whose it is. A key that nobody
//! asks for is refused with the names of those that are, and so is one inside a part, by the part's own type: a
//! misspelt key would else build another image than the one that was asked for.

use std::{collections::BTreeMap, path::Path};

use oer_host_os_process::Parent;

use oer_build_chip_profile::image_sections::ImageSections;
use oer_build_image_checks::{panics::Budget, roots::InstalledTrap, stack::CoverageReview};
use serde_json::Value;

use crate::{
    Result, cached_polls, console, flash_window, harts, installed_trap, instrumentation,
    panic_budget, radio, role, sections, stack_reviews,
};

/// The table's name in a manifest.
const TABLE: &str = "package.metadata.open-radio";

/// A table of a manifest whose keys are asked for one by one.
pub(crate) struct Table<'a> {
    /// Its name, for a message.
    name: String,
    left: BTreeMap<&'a str, &'a Value>,
    known: Vec<&'static str>,
}

impl<'a> Table<'a> {
    /// The table `name` of `package`, empty where it is not declared.
    ///
    /// # Errors
    ///
    /// It is no table.
    pub(crate) fn of(package: &str, name: &str, declared: Option<&'a Value>) -> Result<Self> {
        let left = match declared {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(declared) => declared
                .as_object()
                .ok_or_else(|| format!("{package}: `{name}` is a table, not {declared}"))?
                .iter()
                .map(|(key, value)| (key.as_str(), value))
                .collect(),
        };
        Ok(Self {
            name: format!("{package}: `{name}`"),
            left,
            known: Vec::new(),
        })
    }

    /// What the table says under `key`, which is a key of it from here on.
    pub(crate) fn take(&mut self, key: &'static str) -> Option<&'a Value> {
        self.known.push(key);
        self.left.remove(key).filter(|value| !value.is_null())
    }

    /// Every key of it was asked for.
    ///
    /// # Errors
    ///
    /// One was not: the refusal names it and those that were.
    pub(crate) fn ended(self) -> Result<()> {
        let Some(unknown) = self.left.keys().next() else {
            return Ok(());
        };
        Err(format!(
            "{} has no key `{unknown}`; it has {}",
            self.name,
            self.known
                .iter()
                .map(|key| format!("`{key}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .into())
    }
}

/// What a package declares, each part read by the module whose it is.
#[derive(Debug)]
pub(crate) struct Declared {
    pub(crate) console: console::Console,
    pub(crate) instrumentation: instrumentation::Declared,
    pub(crate) harts: Option<harts::Declared>,
    pub(crate) sections: ImageSections,
    pub(crate) installed: Vec<InstalledTrap>,
    pub(crate) cached_polls: Vec<String>,
    pub(crate) flash_window: oer_build_chip_facts::FlashWindow,
    pub(crate) reviews: Vec<CoverageReview>,
    pub(crate) radio: Option<oer_build_image_radio::Numbers>,
    /// The path of its role; none where it asks for none.
    pub(crate) path: Option<role::Declared>,
    /// None where the package declares none, which an image's build refuses.
    pub(crate) budget: Budget,
}

impl Declared {
    /// What `package` declares in the table `declared`.
    ///
    /// # Errors
    ///
    /// A key that nobody knows, at whatever depth, or a part that is not of its form.
    pub(crate) fn of(package: &str, declared: Option<&Value>) -> Result<Self> {
        let mut table = Table::of(package, TABLE, declared)?;
        let console = table.take(console::KEY);
        let own = table.take(instrumentation::KEY);
        let features = table.take(instrumentation::FEATURES);
        let harts = table.take(harts::KEY);
        let sections = table.take(sections::KEY);
        let installed = table.take(installed_trap::KEY);
        let cached_polls = table.take(cached_polls::KEY);
        let flash_window = table.take(flash_window::KEY);
        let reviews = table.take(stack_reviews::KEY);
        let radio = table.take(radio::KEY);
        let path = table.take(role::KEY);
        let budget = table.take(panic_budget::KEY);
        // The two that are no word to an image: the layer tests' and `cargo hil`'s.
        let _: Option<&Value> = table.take("layer");
        let _: Option<&Value> = table.take("hil-scenario");
        table.ended()?;
        Ok(Self {
            console: console::read(package, console)?,
            instrumentation: instrumentation::Declared::read(package, own, features)?,
            harts: harts
                .map(|harts| harts::Declared::read(package, harts))
                .transpose()?,
            sections: sections::read(package, sections)?,
            installed: installed_trap::read(package, installed)?,
            cached_polls: cached_polls::read(package, cached_polls)?,
            flash_window: flash_window::read(package, flash_window)?,
            reviews: stack_reviews::read(package, reviews)?,
            radio: radio::read(package, radio)?,
            path: role::read(package, path)?,
            budget: panic_budget::read(package, budget)?,
        })
    }
}

/// Whether `package`, whose manifest has the table `declared`, says there nothing that nobody knows: the rule that
/// the layer tests hold every package of the tree to, those that no pipeline builds among them.
///
/// # Errors
///
/// As a build of the package refuses it.
pub fn check(package: &str, declared: &toml::Value) -> Result<()> {
    Declared::of(package, Some(&serde_json::to_value(declared)?)).map(drop)
}

/// An application package of the workspace, with what its manifest declares.
#[derive(Debug)]
pub(crate) struct Manifest {
    /// The workspace's `cargo metadata`.
    workspace: Value,
    package: String,
    pub(crate) declared: Declared,
}

impl Manifest {
    /// The manifest of `package` in the workspace at `root`. A build reads it once.
    ///
    /// # Errors
    ///
    /// `cargo metadata` fails, the workspace has no `package`, or as [`Declared::of`].
    pub(crate) fn read(parent: Parent, root: &Path, package: &str) -> Result<Self> {
        Self::of(workspace_metadata(parent, root)?, package)
    }

    /// The manifest of `package` in the `workspace`'s metadata.
    ///
    /// # Errors
    ///
    /// As [`Self::read`].
    pub(crate) fn of(workspace: Value, package: &str) -> Result<Self> {
        let declared = entry(&workspace, package)?
            .get("metadata")
            .and_then(|metadata| metadata.get("open-radio"));
        Ok(Self {
            declared: Declared::of(package, declared)?,
            package: package.to_owned(),
            workspace,
        })
    }

    /// The harts the image runs on the chip of `profile`, ascending.
    ///
    /// # Errors
    ///
    /// The declaration names a hart outside the chip or one twice, or omits the boot hart.
    pub(crate) fn harts(
        &self,
        profile: &oer_build_chip_profile::Profile,
    ) -> Result<Vec<oer_build_chip_profile::image_harts::ImageHart>> {
        harts::of_chip(&self.package, self.declared.harts.as_ref(), profile)
    }

    /// The path that the image asks for, with the workspace whose packages have its role's program.
    pub(crate) fn path(&self) -> Option<role::InWorkspace<'_>> {
        let declared = self.declared.path.as_ref()?;
        Some(role::InWorkspace {
            declared,
            workspace: &self.workspace,
        })
    }

    /// Whether the image's start paints its stacks.
    ///
    /// # Errors
    ///
    /// None once the manifest was read.
    pub(crate) fn paint(&self) -> Result<oer_build_chip_profile::policy::StackPaint> {
        harts::paint(&self.workspace, &self.package)
    }

    /// The classes of a build with `features`, and with the package's defaults when `default_features`.
    ///
    /// # Errors
    ///
    /// The declaration has a table for a feature that the package has not.
    pub(crate) fn instrumentation(
        &self,
        features: &[String],
        default_features: bool,
    ) -> Result<instrumentation::Instrumentation> {
        self.declared.instrumentation.of_build(
            &self.package,
            &package_features(&self.workspace, &self.package)?,
            &enabled_features(&self.workspace, &self.package, features, default_features)?,
        )
    }

    /// The panic check's contract of the image.
    ///
    /// # Errors
    ///
    /// A package of the workspace has no place in it.
    pub(crate) fn panics(&self) -> Result<oer_build_image_checks::panics::Contract> {
        panic_budget::contract(&self.workspace, &self.declared.budget)
    }
}

/// Hand `command`, which builds a program that is no image, the numbers that the image `package` of the `workspace`'s metadata
/// declares of its radio; without an image, that there are none.
///
/// # Errors
///
/// The workspace has no such package, or as its own build refuses what it declares.
pub fn hand_radio(
    command: &mut oer_host_os_process::Program,
    workspace: &Value,
    package: Option<&str>,
) -> Result<()> {
    let numbers = match package {
        Some(package) => Manifest::of(workspace.clone(), package)?.declared.radio,
        None => None,
    };
    radio::hand(command, numbers)
}

/// The workspace's `cargo metadata --format-version 1`.
///
/// # Errors
///
/// `cargo metadata` fails.
pub fn workspace_metadata(parent: Parent, root: &Path) -> Result<Value> {
    let output = crate::output(
        parent,
        crate::cargo::command(parent).current_dir(root).args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
        ]),
    )
    .map_err(|error| format!("run cargo metadata: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// `package`'s own feature table in `metadata`.
///
/// # Errors
///
/// The workspace has no such package, or its entry has no feature table
/// (`cargo metadata` gives every package one, empty or not).
fn feature_table<'a>(
    metadata: &'a Value,
    package: &str,
) -> Result<&'a serde_json::Map<String, Value>> {
    entry(metadata, package)?
        .get("features")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("the metadata of {package} has no feature table").into())
}

/// The features a build of `package` enables: `features`, with its
/// `default` when `default_features`, and every feature they name through
/// the package's own feature table, each once (a dependency's feature, such
/// as `oer/console`, is named and not followed).
///
/// # Errors
///
/// As [`feature_table`].
fn enabled_features(
    metadata: &Value,
    package: &str,
    features: &[String],
    default_features: bool,
) -> Result<std::collections::BTreeSet<String>> {
    let table = feature_table(metadata, package)?;
    let mut pending: Vec<String> = features.to_vec();
    if default_features {
        pending.push("default".to_owned());
    }
    let mut enabled = std::collections::BTreeSet::new();
    while let Some(feature) = pending.pop() {
        if !enabled.insert(feature.clone()) {
            continue;
        }
        pending.extend(
            table
                .get(&feature)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    Ok(enabled)
}

/// The names in `package`'s own feature table.
///
/// # Errors
///
/// As [`feature_table`].
fn package_features(metadata: &Value, package: &str) -> Result<std::collections::BTreeSet<String>> {
    Ok(feature_table(metadata, package)?.keys().cloned().collect())
}

/// Whether `package` takes `dependency`, itself or through another package of
/// the workspace, for whatever target.
///
/// # Errors
///
/// The workspace has no such package.
pub(crate) fn depends_on(metadata: &Value, package: &str, dependency: &str) -> Result<bool> {
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = names(entry(metadata, package)?);
    while let Some(name) = pending.pop() {
        if name == dependency {
            return Ok(true);
        }
        // One of outside the workspace has no entry here, and takes nothing of it.
        if seen.insert(name)
            && let Ok(entry) = entry(metadata, name)
        {
            pending.extend(names(entry));
        }
    }
    Ok(false)
}

/// The normal dependencies of `entry`, by name.
fn names(entry: &Value) -> Vec<&str> {
    entry
        .get("dependencies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|named| named.get("kind").is_none_or(Value::is_null))
        .filter_map(|named| named.get("name").and_then(Value::as_str))
        .collect()
}

/// `package`'s entry in `metadata`.
fn entry<'a>(metadata: &'a Value, package: &str) -> Result<&'a Value> {
    metadata
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some(package))
        .ok_or_else(|| format!("the workspace has no package {package}").into())
}

#[cfg(test)]
mod tests;
