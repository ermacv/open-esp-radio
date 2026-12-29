//! What an image's console speaks, in `[package.metadata.open-radio]`:
//! `console = "hil"`, the HIL protocol through the agent (`hil/agent`), the
//! verdict its scenario's; absent, text lines ending in `OER-RESULT:`.

use serde_json::Value;

use crate::Result;

pub(crate) const KEY: &str = "console";

/// What an image's console speaks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Console {
    /// Text lines, the verdict an `OER-RESULT:` line.
    Text,
    /// The HIL protocol: the verdict is its scenario's.
    Hil,
}

/// What `package`'s console speaks by its declaration.
///
/// # Errors
///
/// `console` names no protocol.
pub(crate) fn read(package: &str, declared: Option<&Value>) -> Result<Console> {
    match declared {
        None => Ok(Console::Text),
        Some(value) => match value.as_str() {
            Some("hil") => Ok(Console::Hil),
            _ => Err(format!("{package}: `{KEY}` is \"hil\" or absent, not {value}").into()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_speaks_text_unless_it_declares_the_hil_protocol() {
        let said = |console: &str| read("image", Some(&serde_json::json!(console)));
        assert_eq!(read("image", None).unwrap(), Console::Text);
        assert_eq!(said("hil").unwrap(), Console::Hil);
        let error = said("rpc").unwrap_err();
        assert!(error.to_string().contains("\"hil\" or absent"), "{error}");
    }
}
