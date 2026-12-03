//! The workspace's HIL scenarios, from its Cargo metadata.

use std::path::Path;

use serde_json::Value;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The package name prefix of every scenario program.
pub const PREFIX: &str = "oer-hil-scenarios-";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scenario {
    /// The package name without [`PREFIX`].
    pub name: String,
    pub package: String,
    pub description: String,
}

/// How long `cargo metadata --no-deps` of the workspace may take: it reads
/// the manifests and nothing else.
const METADATA_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The workspace's `cargo metadata --no-deps`; Cargo starts under `parent`.
pub fn metadata(parent: oer_tools_os_process::Parent, root: &Path) -> Result<Value> {
    let mut command = oer_tools_os_process::Program::new(
        std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
    );
    command
        .current_dir(root)
        .args(["metadata", "--format-version", "1", "--no-deps", "--locked"]);
    let output = oer_tools_os_process::output(parent, &mut command, METADATA_WAIT)?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// The scenarios among `metadata`'s packages, by name. A package that says
/// it is a scenario without the prefix is an error.
pub fn discover(metadata: &Value) -> Result<Vec<Scenario>> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata lists no packages")?;
    let mut scenarios = Vec::new();
    for package in packages {
        if package.pointer("/metadata/open-radio/hil-scenario") != Some(&Value::Bool(true)) {
            continue;
        }
        let name = package["name"].as_str().ok_or("a package without a name")?;
        let Some(short) = name.strip_prefix(PREFIX) else {
            return Err(format!("scenario package {name} does not start with {PREFIX}").into());
        };
        scenarios.push(Scenario {
            name: short.to_owned(),
            package: name.to_owned(),
            description: package["description"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        });
    }
    scenarios.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(scenarios)
}

/// The scenario called `name`.
pub fn find<'a>(scenarios: &'a [Scenario], name: &str) -> Result<&'a Scenario> {
    scenarios
        .iter()
        .find(|scenario| scenario.name == name)
        .ok_or_else(|| {
            let names = scenarios
                .iter()
                .map(|scenario| scenario.name.as_str())
                .collect::<Vec<_>>();
            format!("no HIL scenario `{name}`; scenarios: {}", names.join(", ")).into()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, scenario: Option<bool>) -> Value {
        let mut package = serde_json::json!({"name": name, "description": format!("{name} text"), "metadata": null});
        if let Some(flag) = scenario {
            package["metadata"] = serde_json::json!({"open-radio": {"hil-scenario": flag}});
        }
        package
    }

    #[test]
    fn only_flagged_packages_are_scenarios_by_their_short_name() {
        let metadata = serde_json::json!({"packages": [
            package("oer-hil-scenarios-zeta", Some(true)),
            package("oer-hil-images-aes", None),
            package("oer-tools-hil-harness", Some(false)),
            package("oer-hil-scenarios-aes", Some(true)),
        ]});
        let scenarios = discover(&metadata).unwrap();
        let names = scenarios
            .iter()
            .map(|scenario| scenario.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["aes", "zeta"]);
        assert_eq!(
            find(&scenarios, "aes").unwrap().package,
            "oer-hil-scenarios-aes"
        );
        let missing = find(&scenarios, "wifi").unwrap_err().to_string();
        assert!(missing.contains("aes, zeta"), "{missing}");
    }

    #[test]
    fn a_flagged_package_outside_the_prefix_is_refused() {
        let metadata = serde_json::json!({"packages": [package("oer-tools-other", Some(true))]});
        assert!(discover(&metadata).is_err());
    }
}
