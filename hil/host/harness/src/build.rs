//! The build a run's images are made with, by role, and the groups of cases
//! each build is for.

use std::collections::BTreeSet;
use std::time::Duration;

use oer_lab_access::laboratory::{
    Claim,
    spectrum::{self, Emits, Spectrum},
};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;

use crate::{Case, Scenario};

/// The build a group of cases is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Build {
    /// Any build of the scenario's images.
    Any,
    /// The image of each role named, built with exactly the features beside it and its package's own choice: none,
    /// for the image as it is. Of a role that is not named nothing is said.
    Roles(&'static [(&'static str, &'static [&'static str])]),
}

/// What a group's cases need of the stand beside the devices.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Need {
    /// The resource of this name, by which the LAB service leases it, and nobody else beside
    /// the run.
    Exclusive(&'static str),
    /// The frequencies of this channel, as the cases use them: what listens beside the run finds its
    /// channel by it.
    Air {
        channel: Ghz2_4Channel,
        need: spectrum::Need,
        emits: Emits,
    },
}

impl Need {
    /// The resource that the stand file has to name; none for a range of the air.
    pub(crate) const fn resource(self) -> Option<&'static str> {
        match self {
            Self::Exclusive(resource) => Some(resource),
            Self::Air { .. } => None,
        }
    }

    pub(crate) fn claims(self) -> Vec<Claim> {
        match self {
            Self::Exclusive(resource) => vec![Claim::exclusive(resource)],
            Self::Air {
                channel,
                need,
                emits,
            } => Spectrum::wifi(channel, need, emits).claims().into(),
        }
    }
}

/// Cases for one build: a scenario says it once for the group.
#[derive(Clone, Copy)]
pub struct Group {
    pub build: Build,
    pub cases: &'static [Case],
    pub needs: &'static [Need],
    /// The cases that judge by what another one of the scenario kept, each with that one.
    pub behind: &'static [(&'static str, &'static str)],
}

impl Group {
    /// `cases`, for any build.
    pub const fn any(cases: &'static [Case]) -> Self {
        Self {
            build: Build::Any,
            cases,
            needs: &[],
            behind: &[],
        }
    }

    /// `cases`, for the images of these roles, each built with exactly the features beside it.
    pub const fn built(
        roles: &'static [(&'static str, &'static [&'static str])],
        cases: &'static [Case],
    ) -> Self {
        Self {
            build: Build::Roles(roles),
            cases,
            needs: &[],
            behind: &[],
        }
    }

    /// These cases, of which each named in `behind` judges by what the one beside it kept: a run that
    /// names the first alone is refused.
    pub const fn behind(self, behind: &'static [(&'static str, &'static str)]) -> Self {
        Self { behind, ..self }
    }

    /// These cases, which need `needs` of the stand: a run that holds one of them leases it,
    /// and a run of other cases alone does not.
    pub const fn leasing(self, needs: &'static [Need]) -> Self {
        Self { needs, ..self }
    }
}

impl core::fmt::Display for Build {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Any => f.write_str("any build"),
            Self::Roles(roles) => {
                for (at, (role, features)) in roles.iter().enumerate() {
                    let between = if at == 0 { "" } else { " " };
                    match features {
                        [] => write!(f, "{between}{role} without features")?,
                        features => write!(f, "{between}{role}={}", features.join(","))?,
                    }
                }
                Ok(())
            }
        }
    }
}

/// The features of each role's image, in the scenario's order of roles.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RoleFeatures(pub(crate) Vec<Vec<String>>);

impl RoleFeatures {
    /// `--features` as given: `<role>=<feature>`, or a bare `<feature>` for a
    /// scenario of one device. A bare one for a scenario of several, and a
    /// role the scenario does not have, are refused by name.
    pub(crate) fn parse(scenario: &Scenario, given: &[String]) -> Result<Self, String> {
        let roles = scenario.roles();
        let mut by_role = vec![Vec::new(); roles.len()];
        for feature in given.iter().filter(|feature| !feature.is_empty()) {
            match (feature.split_once('='), roles) {
                (Some((role, feature)), _) => {
                    let Some(at) = roles.iter().position(|each| each.name == role) else {
                        return Err(format!(
                            "the scenario `{}` has no role `{role}` for --features {role}={feature}",
                            scenario.name
                        ));
                    };
                    if let Some(features) = by_role.get_mut(at) {
                        features.push(feature.to_owned());
                    }
                }
                (None, [_]) => {
                    if let Some(features) = by_role.first_mut() {
                        features.push(feature.clone());
                    }
                }
                (None, _) => {
                    let names = roles
                        .iter()
                        .map(|role| role.name)
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(format!(
                        "--features {feature} names no role, and the scenario `{}` has several \
                         ({names}): use --features <role>={feature}",
                        scenario.name
                    ));
                }
            }
        }
        Ok(Self(by_role))
    }

    /// The features of the role at `at`.
    pub(crate) fn of(&self, at: usize) -> &[String] {
        self.0.get(at).map_or(&[], Vec::as_slice)
    }

    /// Whether `build` is met by these features.
    pub(crate) fn meets(&self, scenario: &Scenario, build: Build) -> bool {
        match build {
            Build::Any => true,
            Build::Roles(roles) => roles.iter().all(|(role, features)| {
                let at = scenario.roles().iter().position(|each| each.name == *role);
                at.is_some_and(|at| {
                    let built = self.of(at).iter().map(String::as_str);
                    built.collect::<BTreeSet<_>>() == features.iter().copied().collect()
                })
            }),
        }
    }
}

/// The cases of `groups` this run is for, `names` alone when given: a group
/// whose build the run does not meet is not in the run. Refused: a case name
/// in two groups of the scenario (a name is the scenario's, once), a name
/// that is no case of the scenario or a case for another build, a case named without the one it
/// stands behind ([`Group::behind`]), and a run whose build no group is for.
pub(crate) fn select<'a>(
    scenario: &Scenario,
    groups: &'a [Group],
    built: &RoleFeatures,
    names: &[String],
) -> Result<Vec<&'a Case>, String> {
    for (at, group) in groups.iter().enumerate() {
        for case in group.cases {
            let again = groups
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != at)
                .find(|(_, other)| other.cases.iter().any(|each| each.name == case.name));
            if let Some((_, other)) = again {
                return Err(format!(
                    "the case `{}` is in two groups of the scenario: for the build {} and \
                     for the build {}",
                    case.name, group.build, other.build
                ));
            }
        }
    }
    if !groups
        .iter()
        .any(|group| built.meets(scenario, group.build))
    {
        let builds = groups
            .iter()
            .map(|group| group.build.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!(
            "no group of the scenario `{}` is for this run's build; its groups are for: {builds}",
            scenario.name
        ));
    }
    for name in names {
        let group = groups
            .iter()
            .find(|group| group.cases.iter().any(|case| case.name == name.as_str()));
        match group {
            None => return Err(format!("the scenario has no case `{name}`")),
            Some(group) if !built.meets(scenario, group.build) => {
                return Err(format!(
                    "the case `{name}` is for the build {}, not this run's",
                    group.build
                ));
            }
            Some(group) => {
                let missing = group
                    .behind
                    .iter()
                    .find(|(case, first)| case == name && !names.iter().any(|name| name == first));
                if let Some((_, first)) = missing {
                    return Err(format!(
                        "the case `{name}` judges by what `{first}` kept: name it too, --case {first}"
                    ));
                }
            }
        }
    }
    Ok(groups
        .iter()
        .filter(|group| built.meets(scenario, group.build))
        .flat_map(|group| group.cases)
        .filter(|case| names.is_empty() || names.iter().any(|name| name == case.name))
        .collect())
}

/// One run of a walk over the builds of a scenario.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Step {
    /// The features of each role's image, as the command line has them; none for the images as they are.
    pub(crate) features: Vec<String>,
    /// Its cases, by name.
    pub(crate) cases: Vec<String>,
}

impl Step {
    /// How long its cases may take together, the builds and the wait for the stand apart.
    pub(crate) fn at_the_most(&self, groups: &[Group]) -> Duration {
        let cases = groups.iter().flat_map(|group| group.cases);
        cases
            .filter(|case| self.cases.iter().any(|name| name == case.name))
            .map(|case| case.within)
            .sum()
    }
}

/// A run for each build that `groups` are for, in their order: of the cases `names`, or of all where none is named. The
/// cases for any build go on the images as they are.
///
/// # Errors
/// No case has one of the names.
pub(crate) fn walk(groups: &[Group], names: &[String]) -> Result<Vec<Step>, String> {
    let known = |name: &&String| {
        let mut cases = groups.iter().flat_map(|group| group.cases);
        cases.any(|case| case.name == name.as_str())
    };
    if let Some(name) = names.iter().find(|name| !known(name)) {
        return Err(format!("the scenario has no case `{name}`"));
    }
    let mut steps = Vec::<Step>::new();
    for group in groups {
        let features = match group.build {
            Build::Any => Vec::new(),
            Build::Roles(roles) => roles
                .iter()
                .flat_map(|(role, features)| {
                    features
                        .iter()
                        .map(move |feature| format!("{role}={feature}"))
                })
                .collect(),
        };
        let cases = group
            .cases
            .iter()
            .filter(|case| names.is_empty() || names.iter().any(|name| name == case.name))
            .map(|case| case.name.to_owned())
            .collect::<Vec<_>>();
        if cases.is_empty() {
            continue;
        }
        match steps.iter_mut().find(|step| step.features == features) {
            Some(step) => step.cases.extend(cases),
            None => steps.push(Step { features, cases }),
        }
    }
    Ok(steps)
}

/// What the groups of `selected` need of the stand, each once.
pub(crate) fn needs(groups: &[Group], selected: &[&Case]) -> Vec<Need> {
    let mut needs = Vec::new();
    for group in groups {
        let runs = group
            .cases
            .iter()
            .any(|case| selected.iter().any(|selected| selected.name == case.name));
        for need in group.needs.iter().filter(|_| runs) {
            if !needs.contains(need) {
                needs.push(*need);
            }
        }
    }
    needs
}

#[cfg(test)]
mod tests;
