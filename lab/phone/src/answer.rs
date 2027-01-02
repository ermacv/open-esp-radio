//! What a script of ours ([`crate::script`]) answers. An answer of another form is
//! refused by how long it was, never by what it said.

use std::net::Ipv4Addr;

use oer_lab_records::phone::{
    PhoneCountry, PhoneEchoes, PhoneFound, PhoneHears, PhoneLink, PhoneSecurity, PhoneWifi,
};
use oer_lab_records::router::EchoCount;

use crate::Result;
use crate::script::Name;

fn unread(what: &str, text: &str) -> String {
    format!(
        "the phone's {what} is of no form we know: {} octets",
        text.len()
    )
}

/// SOURCE: Android 13, `WifiInfo.java`, the constants `SECURITY_TYPE_*`.
fn security(number: u8) -> PhoneSecurity {
    match number {
        0 => PhoneSecurity::Open,
        2 => PhoneSecurity::Wpa2,
        4 => PhoneSecurity::Wpa3,
        other => PhoneSecurity::Other(other),
    }
}

/// What [`crate::script::state`] answered for the networks `ours`.
///
/// # Errors
/// It is of another form.
pub fn state(text: &str, ours: &[Name]) -> Result<PhoneWifi> {
    let refused = || unread("Wi-Fi state", text);
    let mut lines = text.lines().map(str::trim_end);
    let first = lines.next().ok_or_else(refused)?;
    let name = match first {
        "off" => return Ok(PhoneWifi::Off),
        "nowhere" => return Ok(PhoneWifi::Nowhere),
        "another" => return Ok(PhoneWifi::Another),
        joined => joined.strip_prefix("ours ").ok_or_else(refused)?,
    };
    let name = ours
        .iter()
        .find(|known| known.as_str() == name)
        .ok_or_else(refused)?;
    let mut fields = (None, None, None, None);
    for line in lines {
        let (field, value) = line.split_once(": ").ok_or_else(refused)?;
        match field {
            "IP" => fields.0 = Some(value),
            "Security type" => fields.1 = value.parse::<u8>().ok(),
            "Supplicant state" => fields.2 = Some(value),
            "Frequency" => fields.3 = value.strip_suffix("MHz").and_then(|mhz| mhz.parse().ok()),
            _ => return Err(refused()),
        }
    }
    let (address, Some(kind), Some(supplicant), Some(frequency_mhz)) = fields else {
        return Err(refused());
    };
    if supplicant != "COMPLETED" {
        return Ok(PhoneWifi::Nowhere);
    }
    Ok(PhoneWifi::Ours(PhoneLink {
        ssid: name.as_str().to_owned(),
        // `/10.0.0.2`, or a word where there is none.
        address: address
            .and_then(|address| address.trim_start_matches('/').parse::<Ipv4Addr>().ok())
            .filter(|address| !address.is_unspecified()),
        security: security(kind),
        frequency_mhz,
    }))
}

/// What [`crate::script::offered`] answered.
///
/// # Errors
/// It is of another form.
pub fn offered(text: &str) -> Result<bool> {
    match text.trim_end() {
        "" => Ok(false),
        "offered" => Ok(true),
        _ => Err(unread("list of offers", text)),
    }
}

/// What [`crate::script::COUNTRY`] answered.
///
/// # Errors
/// It is no code of two letters or digits.
pub fn country(text: &str) -> Result<PhoneCountry> {
    let code = text.trim_end();
    if code.len() == 2 && code.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        Ok(PhoneCountry {
            code: code.to_owned(),
        })
    } else {
        Err(unread("country", text))
    }
}

/// What [`crate::script::hears`] answered: the nearest of its access points.
///
/// # Errors
/// It is of another form.
pub fn hears(text: &str) -> Result<PhoneHears> {
    let refused = || unread("scan", text);
    let heard = text
        .lines()
        .map(|line| {
            let (frequency, level) = line.trim_end().split_once(' ').ok_or_else(refused)?;
            let frequency = frequency.parse::<u16>().map_err(|_| refused())?;
            let level = level.parse::<i16>().map_err(|_| refused())?;
            Ok((level, frequency))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(heard
        .into_iter()
        .max()
        .map_or(PhoneHears::Nothing, |(dbm, frequency_mhz)| PhoneHears::It {
            frequency_mhz,
            dbm,
        }))
}

/// What [`crate::script::ping`] answered.
///
/// # Errors
/// It is of another form, or not of `count` requests.
pub fn echoes(text: &str, count: EchoCount) -> Result<PhoneEchoes> {
    let refused = || unread("ping", text);
    let answered_us = text
        .lines()
        .filter_map(|line| line.split_once(" time=")?.1.strip_suffix(" ms"))
        .map(|time| micros(time).ok_or_else(refused))
        .collect::<Result<Vec<_>>>()?;
    let summary = text
        .lines()
        .find_map(|line| line.split_once(" packets transmitted, "))
        .ok_or_else(refused)?;
    let sent = summary.0.parse::<u16>().map_err(|_| refused())?;
    let received = summary
        .1
        .split(' ')
        .next()
        .and_then(|count| count.parse().ok());
    if sent != count.get() || received != Some(answered_us.len()) {
        return Err(refused());
    }
    Ok(PhoneEchoes { sent, answered_us })
}

/// What [`crate::script::find`] answered.
///
/// # Errors
/// It is no address.
pub fn found(text: &str) -> Result<PhoneFound> {
    let address = match text.trim_end() {
        "" => None,
        text => Some(text.parse().map_err(|_| unread("ping", text))?),
    };
    Ok(PhoneFound { address })
}

/// `3.25` milliseconds: up to three places behind the point.
fn micros(text: &str) -> Option<u32> {
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if part.len() > 3 || !digits(part) || !digits(whole) {
        return None;
    }
    let whole = whole.parse::<u32>().ok()?.checked_mul(1_000)?;
    whole.checked_add(format!("{part:0<3}").parse().ok()?)
}

#[cfg(test)]
mod tests;
