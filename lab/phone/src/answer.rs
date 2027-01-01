//! What a script of ours ([`crate::script`]) answers. An answer of another form is
//! refused by how long it was, never by what it said.

use std::net::Ipv4Addr;

use oer_lab_records::phone::{
    PhoneCountry, PhoneEchoes, PhoneHears, PhoneLink, PhoneSecurity, PhoneWifi,
};
use oer_lab_records::router::EchoCount;

use crate::Result;
use crate::script::{Name, Spot};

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

/// What [`crate::script::saved`] answered: the number, or that the phone has no such network.
///
/// # Errors
/// It is of another form, or the phone has several of that name.
pub fn saved(text: &str) -> Result<Option<u32>> {
    match text.trim_end() {
        "" => Ok(None),
        number => number
            .parse()
            .map(Some)
            .map_err(|_| unread("list of networks", text)),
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

/// A rectangle of the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bounds {
    left: u16,
    top: u16,
    right: u16,
    bottom: u16,
}

impl Bounds {
    /// `[left,top][right,bottom]`.
    fn read(text: &str) -> Option<Self> {
        let (first, second) = text
            .strip_prefix('[')?
            .strip_suffix(']')?
            .split_once("][")?;
        let corner = |text: &str| {
            let (x, y) = text.split_once(',')?;
            Some((x.parse::<u16>().ok()?, y.parse::<u16>().ok()?))
        };
        let ((left, top), (right, bottom)) = (corner(first)?, corner(second)?);
        (left < right && top < bottom).then_some(Self {
            left,
            top,
            right,
            bottom,
        })
    }

    pub fn middle(self) -> Spot {
        self.at(1, 2)
    }

    /// In the middle of its width, `part` of `of` down its height.
    pub fn at(self, part: u16, of: u16) -> Spot {
        let down = u32::from(self.bottom.abs_diff(self.top))
            .saturating_mul(part.into())
            .checked_div(of.into())
            .and_then(|down| u16::try_from(down).ok())
            .unwrap_or(0);
        Spot {
            x: self.left.midpoint(self.right),
            y: self.top.saturating_add(down).min(self.bottom),
        }
    }
}

/// What is on the phone's screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    /// Not the Wi-Fi settings.
    Elsewhere,
    Settings(Sought),
}

/// Where what we look for in the settings is, if it is there.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Sought {
    pub row: Option<Bounds>,
    /// A text that has our network's name in it.
    pub named: Option<Bounds>,
    pub key: Option<Bounds>,
    pub join: Option<Bounds>,
    pub list: Option<Bounds>,
    /// The title of the dialog that says that a network refused the phone.
    pub refusal: Option<Bounds>,
    /// A text that has the name of one of the stand's networks in it.
    pub ours: Option<Bounds>,
}

/// What lies over the list of networks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Over {
    /// None that we know of: the list itself is in front.
    Nothing,
    /// The dialog that asks for a passphrase.
    Key,
    /// The phone says that a network of the stand's refused it.
    Refusal,
    /// Another window of the settings.
    Another,
}

impl Sought {
    pub fn over(&self) -> Over {
        match (self.key, self.list, self.join) {
            (Some(_), _, _) => Over::Key,
            (None, Some(_), None) => Over::Nothing,
            (None, _, _) if self.refusal.is_some() && self.ours.is_some() => Over::Refusal,
            (None, _, _) => Over::Another,
        }
    }

    /// Our network's row, where a tap meets it: in the list's upper part the settings' title lies over it, and takes the tap.
    pub fn open(&self) -> Option<Bounds> {
        let (row, list) = (self.row?, self.list?);
        let middle = row.middle().y;
        (list.at(1, 5).y..=list.at(9, 10).y)
            .contains(&middle)
            .then_some(row)
    }
}

/// What [`crate::script::look`] answered.
///
/// # Errors
/// It is of another form.
pub fn screen(text: &str) -> Result<Screen> {
    let refused = || unread("screen", text);
    let mut lines = text.lines().map(str::trim_end);
    match lines.next() {
        Some("elsewhere") => return Ok(Screen::Elsewhere),
        Some("settings") => {}
        Some(_) | None => return Err(refused()),
    }
    let mut sought = Sought::default();
    for line in lines {
        let (what, bounds) = line.split_once(' ').ok_or_else(refused)?;
        let place = match what {
            "row" => &mut sought.row,
            "named" => &mut sought.named,
            "key" => &mut sought.key,
            "join" => &mut sought.join,
            "list" => &mut sought.list,
            "refusal" => &mut sought.refusal,
            "ours" => &mut sought.ours,
            _ => return Err(refused()),
        };
        // The first of a kind, from the top of the screen on. One that is scrolled out of sight has no height.
        if place.is_none() {
            *place = Bounds::read(bounds);
        }
    }
    Ok(Screen::Settings(sought))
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
