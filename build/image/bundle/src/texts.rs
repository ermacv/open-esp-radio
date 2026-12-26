//! `texts.json`: what the numbers of texts stand for that an image's program and its bootstrap
//! say ([`oer_protocols_host_link_line`]). Each has a table of its own under its own name.

use std::collections::BTreeMap;

use oer_protocols_host_link_line::{Broken, Description, Descriptions, Entry};
use oer_protocols_host_link_wire::{Level, Table, Text};
use serde::{Deserialize, Serialize};

use crate::Result;

/// The tables of an image, in `texts.json`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Texts {
    pub bootstrap: ImageTexts,
    pub program: ImageTexts,
}

/// The table of one linked image.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImageTexts {
    /// Its name, as the running image says it: eight hexadecimal digits.
    name: String,
    texts: BTreeMap<u32, Said>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
enum Said {
    Line {
        level: Severity,
        file: String,
        line: u32,
        format: String,
    },
    Word(String),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Severity {
    Error,
    Warn,
    Info,
    Debug,
}

impl From<Level> for Severity {
    fn from(level: Level) -> Self {
        match level {
            Level::Error => Self::Error,
            Level::Warn => Self::Warn,
            Level::Info => Self::Info,
            Level::Debug => Self::Debug,
        }
    }
}

impl From<Severity> for Level {
    fn from(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Error,
            Severity::Warn => Self::Warn,
            Severity::Info => Self::Info,
            Severity::Debug => Self::Debug,
        }
    }
}

/// The table of one image as a line is shown by: its name, and each number's text in their order.
pub type Shown<'a> = (Table, Vec<(Text, Entry<'a>)>);

impl Texts {
    /// Both tables, the bootstrap's first.
    ///
    /// # Errors
    ///
    /// As [`ImageTexts::name`] and [`ImageTexts::entries`].
    pub fn tables(&self) -> Result<Vec<Shown<'_>>> {
        [&self.bootstrap, &self.program]
            .into_iter()
            .map(|image| Ok((image.name()?, image.entries()?)))
            .collect()
    }
}

impl ImageTexts {
    /// The table of the image whose section of texts is `section`.
    ///
    /// # Errors
    ///
    /// A description in it does not read, lies where no number reaches, or names its source by a
    /// path of the machine that built it; or the table's name is zero.
    pub fn of(section: &[u8]) -> Result<Self> {
        let texts = Descriptions::new(section)
            .map_err(refused)?
            .map(|text| {
                let (text, entry) = text.map_err(refused)?;
                let said = match entry {
                    Entry::Word(word) => Said::Word(word.to_owned()),
                    Entry::Line(line) => Said::Line {
                        level: line.level.into(),
                        file: line.file.to_owned(),
                        line: line.line,
                        format: line.format.to_owned(),
                    },
                };
                Ok((text.number(), said))
            })
            .collect::<Result<_>>()?;
        let Table(name) = Table::of(section);
        if name == 0 {
            // On the wire a zero says that no table is known.
            return Err(
                "the table of texts has the name 0, which no table may have: change any text of \
                 the image"
                    .into(),
            );
        }
        Ok(Self {
            name: format!("{name:08x}"),
            texts,
        })
    }

    /// Its name.
    ///
    /// # Errors
    ///
    /// The file holds none.
    pub fn name(&self) -> Result<Table> {
        u32::from_str_radix(&self.name, 16)
            .map(Table)
            .map_err(|error| {
                format!("the name of a table of texts, `{}`: {error}", self.name).into()
            })
    }

    /// What each number stands for, in the order of the numbers, as a line is shown by.
    ///
    /// # Errors
    ///
    /// The file has a number that no text has.
    pub fn entries(&self) -> Result<Vec<(Text, Entry<'_>)>> {
        self.texts
            .iter()
            .map(|(number, said)| {
                let text =
                    Text::new(*number).ok_or_else(|| format!("no text has the number {number}"))?;
                let entry = match said {
                    Said::Word(word) => Entry::Word(word),
                    Said::Line {
                        level,
                        file,
                        line,
                        format,
                    } => Entry::Line(Description {
                        level: (*level).into(),
                        file,
                        line: *line,
                        format,
                    }),
                };
                Ok((text, entry))
            })
            .collect()
    }
}

fn refused(broken: Broken) -> String {
    match broken {
        Broken::Begins => {
            "the image has no section of texts, or its first octet is a text's".into()
        }
        Broken::Description { at } => format!("the text at {at} of the image does not read"),
        Broken::TooFar { at } => {
            format!("the text at {at} of the image lies farther than a number reaches")
        }
        Broken::ForeignPath { at } => format!(
            "the line at {at} of the image names its source by a path of this machine: a \
             package outside of the workspace says a line, or the build does not run in the \
             workspace's root"
        ),
    }
}

#[cfg(test)]
mod tests;
