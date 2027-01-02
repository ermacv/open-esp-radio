//! The numbers by which an image chooses the memory of its radio, in
//! `[package.metadata.open-radio.radio]`:
//!
//! ```toml
//! [package.metadata.open-radio.radio]
//! receive-window = 32          # frames of an A-MPDU that is received; 1, each alone
//! longest-chain = 32           # frames of an A-MPDU that is sent; 1, each alone
//! gathers = "beside-the-air"   # the next chain, or "behind-the-air"
//! ring = 32                    # descriptors of the receive ring
//! units-over-buffers = 4       # places of a received unit over several buffers
//! highest-format = "ht"        # what the radio is at the most: "ht", or "he"
//! ```
//!
//! This is the one description of their form. The image pipeline (`build/image/build`) reads them from the
//! manifest and hands them to the build in [`VARIABLE`]; the recipe of the package that puts the radio
//! together renders them as constants ([`rendered`]). What a number may be, and what follows from it, that
//! package's code says where it compiles: here a number is a number.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// The variable that carries the numbers from the pipeline to the recipe, as the lines of the manifest's table.
/// `.cargo/config.toml` has a value for what the pipeline does not start.
pub const VARIABLE: &str = "OER_RADIO";

/// What the variable says for an image that names no numbers.
const NONE: &str = "none";

/// The numbers of an image's radio.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Numbers {
    /// The most frames of an A-MPDU that is received, the window of its agreement.
    receive_window: u16,
    /// The most frames of an A-MPDU that is sent.
    longest_chain: u16,
    /// When the next chain is gathered.
    gathers: Gathers,
    /// The descriptors of the receive ring.
    ring: u16,
    /// The places where a received unit over several buffers is joined.
    units_over_buffers: u16,
    /// What the radio is at the most.
    highest_format: HighestFormat,
    /// The places for the clients of an access point; an image without one names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clients: Option<u8>,
}

impl Numbers {
    /// Those that `variable` carries.
    fn carried(variable: Option<&str>) -> Result<Self, String> {
        match variable {
            None => Err(format!(
                "{VARIABLE} is not set: nothing hands the radio's numbers to this build"
            )),
            Some(NONE) => Err(
                "the image has a radio and names no numbers of it: [package.metadata.open-radio.radio] of its \
                 manifest says receive-window, longest-chain, gathers, ring, units-over-buffers and highest-format"
                    .to_owned(),
            ),
            Some(text) => toml::from_str(text).map_err(|error| format!("{VARIABLE}: {error}")),
        }
    }
}

/// When the next chain is gathered.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Gathers {
    /// While one is on the air, in buffers of its own.
    BesideTheAir,
    /// Behind it, in the same buffers.
    BehindTheAir,
}

/// The highest format of the radio, whose code is in the image with those below it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum HighestFormat {
    /// IEEE 802.11n.
    Ht,
    /// IEEE 802.11ax.
    He,
}

/// The value of [`VARIABLE`] for an image that declares `numbers`. One that declares none has a value too, by
/// which a recipe that needs them refuses: so nothing of the environment stands in for them.
///
/// # Errors
///
/// The numbers have no text.
pub fn handed(numbers: Option<Numbers>) -> Result<String, toml::ser::Error> {
    numbers.map_or_else(|| Ok(NONE.to_owned()), |numbers| toml::to_string(&numbers))
}

/// The constants of the numbers that `variable` carries: `WINDOW`, `CHAIN`, `RING`, `LONG` and `CLIENTS`, and two types:
/// `Gathers`, which is `BesideTheAir` or `BehindTheAir` of the code that includes them, and `Highest`, its
/// `HighestHt` or `HighestHe`.
///
/// # Errors
///
/// The build was handed none, the image declares none, or they are not of the form: with a text for whoever
/// writes the manifest.
pub fn rendered(variable: Option<&str>) -> Result<String, String> {
    let numbers = Numbers::carried(variable)?;
    let gathers = match numbers.gathers {
        Gathers::BesideTheAir => "BesideTheAir",
        Gathers::BehindTheAir => "BehindTheAir",
    };
    let highest = match numbers.highest_format {
        HighestFormat::Ht => "HighestHt",
        HighestFormat::He => "HighestHe",
    };
    Ok(format!(
        "/// The most frames of an A-MPDU that is received, the window of its agreement; one, each frame alone.\n\
         pub const WINDOW: usize = {};\n\
         /// The most frames of an A-MPDU that is sent; one, each frame alone.\n\
         pub const CHAIN: usize = {};\n\
         /// When the next chain is gathered.\n\
         pub type Gathers = {gathers};\n\
         /// The descriptors of the receive ring.\n\
         pub const RING: usize = {};\n\
         /// The places where a received unit over several buffers is joined.\n\
         pub const LONG: usize = {};\n\
         /// What the radio is at the most.\n\
         pub type Highest = {highest};\n\
         /// The places for the clients of an access point, of an image that has one.\n\
         pub const CLIENTS: Option<usize> = {:?};\n",
        numbers.receive_window,
        numbers.longest_chain,
        numbers.ring,
        numbers.units_over_buffers,
        numbers.clients
    ))
}

/// The longest chain alone of the numbers that `variable` carries, for an image's network, whose sockets are as
/// long as the chains that they fill.
///
/// # Errors
///
/// As [`rendered`].
pub fn longest_chain(variable: Option<&str>) -> Result<u16, String> {
    Numbers::carried(variable).map(|numbers| numbers.longest_chain)
}

/// The places for the clients of an access point, of the numbers that `variable` carries, for an image's network, which has
/// a neighbor for each; none of an image without an access point.
///
/// # Errors
///
/// As [`rendered`].
pub fn clients(variable: Option<&str>) -> Result<Option<u8>, String> {
    Numbers::carried(variable).map(|numbers| numbers.clients)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "receive-window = 5\nlongest-chain = 7\ngathers = \"behind-the-air\"\nring = 9\nunits-over-buffers = 3\nhighest-format = \"he\"\n";

    #[test]
    fn what_a_manifest_says_is_what_the_code_gets() {
        let numbers = toml::from_str::<Numbers>(TABLE).unwrap();
        let constants = rendered(Some(&handed(Some(numbers)).unwrap())).unwrap();
        for constant in [
            "WINDOW: usize = 5;",
            "CHAIN: usize = 7;",
            "type Gathers = BehindTheAir;",
            "RING: usize = 9;",
            "LONG: usize = 3;",
            "type Highest = HighestHe;",
        ] {
            assert!(constants.contains(constant), "{constant} in {constants}");
        }
        assert!(
            constants.contains("CLIENTS: Option<usize> = None;"),
            "{constants}"
        );
        let with_clients = format!("{TABLE}clients = 15\n");
        let constants = rendered(Some(&with_clients)).unwrap();
        assert!(
            constants.contains("CLIENTS: Option<usize> = Some(15);"),
            "{constants}"
        );
        assert_eq!(longest_chain(Some(TABLE)), Ok(7));
        assert_eq!(clients(Some(TABLE)), Ok(None));
        assert_eq!(clients(Some(&with_clients)), Ok(Some(15)));
    }

    #[test]
    fn an_image_that_names_none_is_told_what_to_name() {
        let refused = rendered(Some(&handed(None).unwrap())).unwrap_err();
        assert!(
            refused.contains("[package.metadata.open-radio.radio]"),
            "{refused}"
        );
        assert!(rendered(None).unwrap_err().contains(VARIABLE));
    }

    #[test]
    fn a_number_left_out_and_one_too_many_are_refused() {
        let short = TABLE.replace("ring = 9\n", "");
        assert!(rendered(Some(&short)).unwrap_err().contains("ring"));
        let long = format!("{TABLE}staging = 3\n");
        assert!(rendered(Some(&long)).unwrap_err().contains("staging"));
    }
}
