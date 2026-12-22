//! A field's bits as a model writes them: `"n"` or `"high:low"`.

use oer_portable_values_bounded::{Index, Length};

/// `"n"` or `"high:low"` as (low, width): a bit of the 32 and a width of at
/// most 32; the error names why the text is no field.
pub fn parse(bits: &str) -> Result<(Index<32>, Length<32>), &'static str> {
    let number = |text: &str| text.trim().parse::<u32>().map_err(|_| "not a bit number");
    let (high, low) = match bits.split_once(':') {
        Some((high, low)) => (number(high)?, number(low)?),
        None => {
            let bit = number(bits)?;
            (bit, bit)
        }
    };
    if high < low {
        return Err("high is below low");
    }
    let bit = |number: u32| {
        usize::try_from(number)
            .ok()
            .and_then(|number| Index::<32>::new(number).ok())
            .ok_or("above bit 31")
    };
    let (low, high) = (bit(low)?, bit(high)?);
    // `low <= high < 32`: the width is 1 to 32.
    let width = high
        .get()
        .checked_sub(low.get())
        .and_then(|span| span.checked_add(1))
        .and_then(|width| Length::<32>::new(width).ok())
        .ok_or("high is below low")?;
    Ok((low, width))
}

/// A width's bits as a number, for arithmetic and the generated text.
pub fn count(width: Length<32>) -> u32 {
    u32::from(width.to_u8())
}

/// The unsigned type holding `bits` bits.
pub fn storage(bits: u32) -> &'static str {
    match bits {
        0..=8 => "u8",
        9..=16 => "u16",
        _ => "u32",
    }
}

/// The mask of the lowest `width` bits of a word, the whole word from 32 on.
pub fn ones(width: u32) -> u32 {
    1_u32
        .checked_shl(width)
        .map_or(u32::MAX, |bit| bit.wrapping_sub(1))
}
