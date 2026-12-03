//! Who owns a stand lease: any agent that uses the stand, by a free-form
//! name. Every lease is charged to an owner, so an agent uses one name
//! every time; `oer_tools_lab_client::owner` finds the name a command acts
//! under.

use serde::{Deserialize, Serialize};

/// An agent that uses the stand: a name of lower-case letters, digits,
/// `-`, `_` and `.`, starting with a letter or digit.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Owner(String);

impl Owner {
    pub fn new(name: &str) -> std::result::Result<Self, NotAnOwner> {
        let valid = (1..=64).contains(&name.len())
            && name
                .bytes()
                .next()
                .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
            && name.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'-' | b'_' | b'.')
            });
        if valid {
            Ok(Self(name.to_owned()))
        } else {
            Err(NotAnOwner(name.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Owner {
    type Error = NotAnOwner;

    fn try_from(name: String) -> std::result::Result<Self, NotAnOwner> {
        Self::new(&name)
    }
}

impl From<Owner> for String {
    fn from(owner: Owner) -> Self {
        owner.0
    }
}

impl std::fmt::Display for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A name that is not an owner's.
#[derive(Debug)]
pub struct NotAnOwner(pub String);

impl std::fmt::Display for NotAnOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{}` is not an owner name: lower-case letters, digits, `-`, `_` and `.`, at most \
             64, starting with a letter or digit",
            self.0
        )
    }
}

impl std::error::Error for NotAnOwner {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owner_is_any_well_formed_name() {
        for name in ["wifi", "802154", "chip-b", "my-new-agent", "a.b_c"] {
            assert_eq!(Owner::new(name).unwrap().as_str(), name);
        }
        for name in ["", "Wifi", "-x", "a b", "a/b"] {
            assert!(Owner::new(name).is_err(), "{name}");
        }
        assert!(serde_json::from_str::<Owner>("\"Bad Name\"").is_err());
    }
}
