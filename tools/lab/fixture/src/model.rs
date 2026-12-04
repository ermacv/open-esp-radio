use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    LinuxNet,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LinuxNet => "linux-net",
        }
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(self.as_str())
    }
}

impl FromStr for Provider {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "linux-net" => Ok(Self::LinuxNet),
            _ => Err("provider must be linux-net".to_owned()),
        }
    }
}
