//! `init_data`: ESP-IDF's default PHY table read from its pinned source
//! file, each entry a literal or the file's one macro over the one
//! setting it names. Nothing of the table is in this tree.

/// The pinned artifact holding the table.
pub const ARTIFACT: &str = "esp-idf-phy/components/esp_phy/esp32s31/phy_init_data.c";

/// The table's length.
///
/// SOURCE: ESP-IDF `components/esp_phy/include/esp_phy_init.h`,
/// `esp_phy_init_data_t`: `uint8_t params[128]` for every target but the
/// ESP32-C5.
pub const LENGTH: usize = 128;

/// `CONFIG_ESP_PHY_MAX_TX_POWER`, the one setting the table names: its
/// default.
///
/// SOURCE: ESP-IDF `components/esp_phy/Kconfig`, `ESP_PHY_MAX_TX_POWER`
/// defaults to `ESP_PHY_MAX_WIFI_TX_POWER`, whose default is 20.
const MAX_TX_POWER: u32 = 20;

/// The definition the table starts after.
const DEFINITION: &str = "esp_phy_init_data_t phy_init_data";

/// The table of `source`, the pinned file's text.
///
/// # Errors
///
/// The definition is not found, an entry is neither a literal nor the
/// macro over the setting, a value passes a byte, or the entries are not
/// [`LENGTH`].
pub fn table(source: &str) -> Result<[u8; LENGTH], String> {
    let source = without_comments(source);
    let after = source
        .find(DEFINITION)
        .and_then(|at| source.get(at..))
        .ok_or_else(|| format!("no `{DEFINITION}` in {ARTIFACT}"))?;
    let open = after
        .find("{ {")
        .ok_or_else(|| format!("`{DEFINITION}` opens no `{{ {{` in {ARTIFACT}"))?;
    let body = after.get(open.saturating_add(3)..).unwrap_or_default();
    let close = body
        .find("} }")
        .ok_or_else(|| format!("`{DEFINITION}` closes no `}} }}` in {ARTIFACT}"))?;
    let mut entries = body
        .get(..close)
        .unwrap_or_default()
        .split(',')
        .map(str::trim);
    let mut values = Vec::with_capacity(LENGTH);
    while let Some(entry) = entries.next() {
        let value = match entry.strip_prefix("LIMIT(") {
            Some(first) => limit(first, entries.next().zip(entries.next()))?,
            None => literal(entry)?,
        };
        values.push(byte(value)?);
    }
    let found = values.len();
    values
        .try_into()
        .map_err(|_| format!("{ARTIFACT}: {found} entries, not {LENGTH}"))
}

/// The macro `LIMIT(val, low, high)` over the setting, its first argument
/// `first` and the two after it `rest`, if there are two.
///
/// SOURCE: ESP-IDF `components/esp_phy/esp32s31/include/phy_init_data.h`,
/// `LIMIT(val, low, high) ((val < low) ? low : (val > high) ? high : val)`.
fn limit(first: &str, rest: Option<(&str, &str)>) -> Result<u32, String> {
    let value = match first.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["CONFIG_ESP_PHY_MAX_TX_POWER", "*", factor] => {
            MAX_TX_POWER.saturating_mul(literal(factor)?)
        }
        _ => {
            return Err(format!(
                "{ARTIFACT}: `LIMIT({first}` names no known setting"
            ));
        }
    };
    let Some((low, high)) = rest else {
        return Err(format!(
            "{ARTIFACT}: `LIMIT({first}` has not three arguments"
        ));
    };
    let low = literal(low)?;
    let high = literal(
        high.strip_suffix(')')
            .ok_or_else(|| format!("{ARTIFACT}: `LIMIT({first}` does not close"))?,
    )?;
    Ok(if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    })
}

/// A C integer literal, hexadecimal or decimal.
fn literal(text: &str) -> Result<u32, String> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => text.parse(),
    }
    .map_err(|_| format!("{ARTIFACT}: `{text}` is no literal"))
}

fn byte(value: u32) -> Result<u8, String> {
    u8::try_from(value).map_err(|_| format!("{ARTIFACT}: {value} passes a byte"))
}

/// `source` without its `/* */` and `//` comments.
fn without_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    loop {
        let block = rest.find("/*");
        let line = rest.find("//");
        let (at, end) = match (block, line) {
            (Some(block), Some(line)) if line < block => (line, "\n"),
            (Some(block), _) => (block, "*/"),
            (None, Some(line)) => (line, "\n"),
            (None, None) => break,
        };
        out.push_str(rest.get(..at).unwrap_or_default());
        let after = rest.get(at.saturating_add(2)..).unwrap_or_default();
        rest = match after.find(end) {
            Some(close) => after
                .get(close.saturating_add(end.len())..)
                .unwrap_or_default(),
            None => "",
        };
        out.push(' ');
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(entries: &str) -> String {
        format!(
            "/* a header */\nconst char magic[] = \"X\";\n\
             const esp_phy_init_data_t phy_init_data= {{ {{\n{entries}\n}} }};\n"
        )
    }

    fn zeros(count: usize) -> String {
        vec!["0x00"; count].join(",\n")
    }

    #[test]
    fn a_table_of_literals_and_the_macro_is_read_in_order() {
        let source = file(&format!(
            "0x1, // the first\n 0,\n LIMIT(CONFIG_ESP_PHY_MAX_TX_POWER * 4, 0, 0x54),\n\
             LIMIT(CONFIG_ESP_PHY_MAX_TX_POWER * 4, 0, 0x48),\n{},\n0x51",
            zeros(LENGTH - 5)
        ));
        let table = table(&source).expect("read");
        assert_eq!(table[..4], [1, 0, 0x50, 0x48]);
        assert_eq!(table[LENGTH - 1], 0x51);
        assert!(table[4..LENGTH - 1].iter().all(|&value| value == 0));
    }

    #[test]
    fn a_table_of_another_length_is_refused() {
        let error = table(&file(&zeros(LENGTH - 1))).expect_err("short");
        assert!(error.contains("127 entries"), "{error}");
        assert!(table(&file(&zeros(LENGTH + 1))).is_err());
    }

    #[test]
    fn an_entry_the_reader_does_not_know_is_refused() {
        for entry in ["SOME_MACRO", "LIMIT(CONFIG_OTHER * 4, 0, 0x50)", "0x100"] {
            let source = file(&format!("{entry},\n{}", zeros(LENGTH - 1)));
            assert!(table(&source).is_err(), "{entry}");
        }
    }

    #[test]
    fn a_file_without_the_definition_is_refused() {
        assert!(table("const int other = { { 1 } };").is_err());
    }

    #[test]
    fn a_comment_inside_the_table_is_not_an_entry() {
        let source = file(&format!("/* 0x7, */ 0x2,\n{}", zeros(LENGTH - 1)));
        assert_eq!(table(&source).expect("read")[0], 2);
    }
}
