//! MEASURE, not for main: the words that our registration writes over the models, as
//! `cargo vendor-run written FILE` tells them (`OER_REGISTRATION_WORDS` names the file), read on
//! the board right after its registration, in three boots. A record: nothing is judged but that
//! every place that the image reads was read.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{
    BringUp, BroughtUp, KEEP_PAGE, KeepWords, KeptWords, RegisterPlace, WordsKept, WordsToKeep,
};

use crate::{BRING_UP, RECEIVER, STEP};

const BOOTS: usize = 3;

fn number(text: &str) -> Result<u32, Failure> {
    text.strip_prefix("0x")
        .map_or_else(|| text.parse(), |hex| u32::from_str_radix(hex, 16))
        .map_err(|error| Failure::Incomplete(format!("{text}: {error}")))
}

fn places(text: &str) -> Result<Vec<RegisterPlace>, Failure> {
    let byte = |text: &str| -> Result<u8, Failure> {
        u8::try_from(number(text)?).map_err(|error| Failure::Incomplete(error.to_string()))
    };
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter_map(|line| match line.as_slice() {
            ["word", _, address, ..] => Some(number(address).map(RegisterPlace::Word)),
            ["analog", block, index, ..] => Some(byte(block).and_then(|block| {
                Ok(RegisterPlace::Analog {
                    block,
                    index: byte(index)?,
                })
            })),
            _ => None,
        })
        .collect()
}

pub(crate) fn registration_words(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let file = std::env::var("OER_REGISTRATION_WORDS")
        .map_err(|error| Failure::Incomplete(format!("OER_REGISTRATION_WORDS: {error}")))?;
    let text = std::fs::read_to_string(&file)
        .map_err(|error| Failure::Incomplete(format!("{file}: {error}")))?;
    let places = places(&text)?;
    let mut unread = 0_usize;
    for boot in 0..BOOTS {
        let receiver = cx.device(RECEIVER)?;
        receiver.reset()?;
        // What the image is not to read: a word that is not aligned, a word of the PMU, a word of
        // the MAC that a read changes, SRAM.
        let mut never = [None; KEEP_PAGE];
        for (slot, address) in
            never
                .iter_mut()
                .zip([0x2010_0001, 0x2070_401c, 0x2010_40f0, 0x2f01_0000])
        {
            *slot = Some(RegisterPlace::Word(address));
        }
        match receiver.call(
            KeepWords {
                first: 0,
                places: never,
            },
            STEP,
        )? {
            WordsToKeep::Taken { refused: 0b1111 } => {}
            other => {
                return Err(Failure::Fail(format!(
                    "the image judges no address: {other:?}"
                )));
            }
        }
        let mut refused = Vec::new();
        for (page, part) in places.chunks(KEEP_PAGE).enumerate() {
            let mut asked = [None; KEEP_PAGE];
            for (slot, place) in asked.iter_mut().zip(part) {
                *slot = Some(*place);
            }
            let first = u16::try_from(page * KEEP_PAGE)
                .map_err(|error| Failure::Incomplete(error.to_string()))?;
            match receiver.call(
                KeepWords {
                    first,
                    places: asked,
                },
                STEP,
            )? {
                WordsToKeep::Taken { refused: mask } => refused.extend(
                    part.iter()
                        .enumerate()
                        .filter(|(at, _)| mask & (1 << at) != 0)
                        .map(|(_, place)| *place),
                ),
                other @ WordsToKeep::Refused(_) => return Err(Failure::Fail(format!("{other:?}"))),
            }
        }
        match receiver.call(BringUp, BRING_UP)? {
            BroughtUp::Up { .. } => {}
            other => return Err(Failure::Fail(format!("bring-up: {other:?}"))),
        }
        let mut read = Vec::new();
        for (page, part) in places.chunks(KEEP_PAGE).enumerate() {
            let first = u16::try_from(page * KEEP_PAGE)
                .map_err(|error| Failure::Incomplete(error.to_string()))?;
            let values = match receiver.call(KeptWords { first }, STEP)? {
                WordsKept::Page(values) => values,
                other @ WordsKept::Refused(_) => return Err(Failure::Fail(format!("{other:?}"))),
            };
            for (place, value) in part.iter().zip(values) {
                if value.is_none() && !refused.contains(place) {
                    unread += 1;
                }
                read.push(serde_json::json!({
                    "place": match place {
                        RegisterPlace::Word(address) => format!("{address:#010x}"),
                        RegisterPlace::Analog { block, index } => format!("{block},{index}"),
                    },
                    "read": value,
                }));
            }
        }
        cx.measure(format!("registration-words.{boot}"), read.into());
        cx.measure(
            format!("registration-words.{boot}.refused"),
            serde_json::json!(format!("{refused:x?}")),
        );
    }
    if unread == 0 {
        Ok(())
    } else {
        Err(Failure::Fail(format!("{unread} places not read")))
    }
}
