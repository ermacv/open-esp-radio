//! What a program wants to be found by: a host's name, and its services.

use oer_portable_values_bounded::Index;
use oer_protocols_network_wire::dns::multicast::{KeptLabel, Label, ServiceKind, Texts};

/// The most octets of a label. SOURCE: RFC 1035, 2.3.4.
const LABEL: usize = 63;
/// The number of a name goes round behind this one: four digits.
const LAST: u16 = 9999;

/// The name that a host would have, without `.local`.
///
/// ```
/// use oer_protocols_network_mdns_core::HostName;
/// const LAMP: HostName<'_> = match HostName::new("lamp") {
///     Some(name) => name,
///     None => panic!("a host's name"),
/// };
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostName<'a>(Label<'a>);

impl<'a> HostName<'a> {
    /// `None`: it has another octet than letters, digits and hyphens, begins or ends with a hyphen, or is not one to 63
    /// octets long.
    ///
    /// SOURCE: RFC 1123, 2.1, for what browsers and others take as a host's.
    #[must_use]
    pub const fn new(name: &'a str) -> Option<Self> {
        let octets = name.as_bytes();
        if let [b'-', ..] | [.., b'-'] = octets {
            return None;
        }
        let mut rest = octets;
        while let [octet, behind @ ..] = rest {
            if !matches!(octet, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-') {
                return None;
            }
            rest = behind;
        }
        match Label::new(octets) {
            Some(label) => Some(Self(label)),
            None => None,
        }
    }

    /// As others are asked for.
    #[must_use]
    pub const fn label(self) -> Label<'a> {
        self.0
    }
}

/// A service that a program has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Service<'a> {
    name: Label<'a>,
    pub(crate) kind: ServiceKind<'a>,
    pub(crate) port: u16,
    pub(crate) texts: Texts<'a>,
}

impl<'a> Service<'a> {
    /// `name` is what people read in a list of them: any text. `None`: it is not one to 63 octets long, or has a control
    /// character.
    ///
    /// SOURCE: RFC 6763, 4.1.1.
    #[must_use]
    pub const fn new(
        name: &'a str,
        kind: ServiceKind<'a>,
        port: u16,
        texts: Texts<'a>,
    ) -> Option<Self> {
        let mut rest = name.as_bytes();
        while let [octet, behind @ ..] = rest {
            if matches!(octet, 0..=0x1F | 0x7F) {
                return None;
            }
            rest = behind;
        }
        match Label::new(name.as_bytes()) {
            Some(name) => Some(Self {
                name,
                kind,
                port,
                texts,
            }),
            None => None,
        }
    }
}

/// What a program wants to be found by: a host's name and `SERVICES` services.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a, const SERVICES: usize> {
    host: HostName<'a>,
    pub(crate) services: [Service<'a>; SERVICES],
}

impl<'a> Found<'a, 1> {
    /// With one service: there is none to be like it.
    #[must_use]
    pub const fn one(host: HostName<'a>, service: Service<'a>) -> Self {
        Self {
            host,
            services: [service],
        }
    }
}

impl<'a, const SERVICES: usize> Found<'a, SERVICES> {
    /// `None`: two services of one kind have one name, whatever the case of its letters.
    #[must_use]
    pub fn new(host: HostName<'a>, services: [Service<'a>; SERVICES]) -> Option<Self> {
        let alike = |one: &Service<'_>, other: &Service<'_>| {
            one.kind.is(other.kind) && one.name.octets().eq_ignore_ascii_case(other.name.octets())
        };
        let mut rest = &services[..];
        while let [one, behind @ ..] = rest {
            if behind.iter().any(|other| alike(one, other)) {
                return None;
            }
            rest = behind;
        }
        Some(Self { host, services })
    }

    /// The host's name by its number.
    pub(crate) fn host(&self, number: Number) -> KeptLabel {
        numbered(Form::Host, self.host.0, number)
    }

    pub(crate) fn service(&self, at: Index<SERVICES>, number: Number) -> KeptLabel {
        numbered(Form::Service, at.entry(&self.services).name, number)
    }

    /// Whether the service at `at` is the first of its kind: it speaks for the kind.
    pub(crate) fn is_first(&self, at: Index<SERVICES>) -> bool {
        let kind = at.entry(&self.services).kind;
        let first = self.services.iter().position(|other| other.kind.is(kind));
        first == Some(at.get())
    }
}

/// How often a name was another's. What a name is then follows from what the program gave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Number(u16);

impl Number {
    /// The name is as it was given.
    pub(crate) const GIVEN: Self = Self(0);

    /// Of the next name. It goes round behind as many as there are, so that there is always a next one.
    pub(crate) const fn next(self) -> Self {
        Self(match self.0.wrapping_add(1) {
            LAST => 0,
            next => next,
        })
    }
}

/// How a name tells its number. SOURCE: RFC 6762, 9, and its example of a service.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Form {
    /// `lamp-2`.
    Host,
    /// `Lamp (2)`.
    Service,
}

impl Form {
    const fn around(self) -> (&'static [u8], &'static [u8]) {
        match self {
            Self::Host => (b"-", b""),
            Self::Service => (b" (", b")"),
        }
    }

    /// What of `given` stands before its number, and that: 1 where it has none.
    fn parts(self, given: &[u8]) -> (&[u8], u16) {
        let whole = (given, 1);
        let (before, after) = self.around();
        let Some(rest) = given.strip_suffix(after) else {
            return whole;
        };
        let digits = rest
            .iter()
            .rev()
            .take_while(|octet| octet.is_ascii_digit())
            .count();
        let Some((front, digits)) = rest.split_at_checked(rest.len().saturating_sub(digits)) else {
            return whole;
        };
        let number = match digits {
            [b'1'..=b'9', _, _, _] | [b'1'..=b'9', _, _] | [b'1'..=b'9', _] | [b'2'..=b'9'] => {
                digits.iter().fold(0_u16, |number, digit| {
                    let digit = u16::from(digit.wrapping_sub(b'0'));
                    number.wrapping_mul(10).wrapping_add(digit)
                })
            }
            _ => return whole,
        };
        match front.strip_suffix(before) {
            Some(name) if !name.is_empty() => (name, number),
            _ => whole,
        }
    }
}

/// `given` with its number so many on. Where both are longer than a label, the name before the number is cut, and not within
/// a letter (RFC 6763, 4.1.1).
fn numbered(form: Form, given: Label<'_>, number: Number) -> KeptLabel {
    if number == Number::GIVEN {
        return KeptLabel::of(given);
    }
    let (name, first) = form.parts(given.octets());
    // From the first on round to it: behind the last comes 1, which is the name alone.
    let on = first.wrapping_sub(1).wrapping_add(number.0);
    let number = on.checked_rem(LAST).unwrap_or(0).wrapping_add(1);
    let text = digits(number);
    let (before, after) = form.around();
    let behind = if number == 1 {
        [&[][..], &[], &[]]
    } else {
        let zeroes = text.iter().take_while(|digit| **digit == b'0').count();
        [before, text.get(zeroes..).unwrap_or(&[]), after]
    };
    // Seven octets at the most.
    let length = behind
        .iter()
        .fold(0_usize, |all, part| all.saturating_add(part.len()));
    let mut room = LABEL.saturating_sub(length).min(name.len());
    // Octets of 10xxxxxx go on with a letter (RFC 3629, 3).
    while matches!(name.get(room), Some(0x80..=0xBF)) {
        room = room.saturating_sub(1);
    }
    // A name has an octet, and a label room for more than a number: something is left of it.
    let name = name.get(..room).and_then(Label::new).unwrap_or(given);
    let mut made = KeptLabel::of(name);
    for part in behind {
        made.append(part);
    }
    made
}

/// The four last digits of `number`.
fn digits(number: u16) -> [u8; 4] {
    [1000, 100, 10, 1].map(|of| {
        let digit = number.checked_div(of).and_then(|left| left.checked_rem(10));
        // Below ten.
        b'0'.wrapping_add(u8::try_from(digit.unwrap_or(0)).unwrap_or(0))
    })
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::string::String;
    use std::vec::Vec;

    fn names(form: Form, given: &str, count: usize) -> Vec<String> {
        let mut number = Number::GIVEN;
        let mut all = Vec::new();
        for _ in 0..count {
            let label = numbered(form, Label::new(given.as_bytes()).unwrap(), number);
            all.push(String::from_utf8(label.label().octets().to_vec()).unwrap());
            number = number.next();
        }
        all
    }

    /// RFC 6762, 9: a name that has a number goes on from it, and one that has none begins with 2.
    #[test]
    fn the_next_name_has_the_next_number() {
        assert_eq!(names(Form::Host, "lamp", 3), ["lamp", "lamp-2", "lamp-3"]);
        assert_eq!(
            names(Form::Host, "lamp-9", 3),
            ["lamp-9", "lamp-10", "lamp-11"]
        );
        assert_eq!(
            names(Form::Service, "Lamp", 3),
            ["Lamp", "Lamp (2)", "Lamp (3)"]
        );
        assert_eq!(
            names(Form::Service, "Lamp (2)", 2),
            ["Lamp (2)", "Lamp (3)"]
        );
        for (given, next) in [
            ("lamp-1", "lamp-1-2"),
            ("lamp-007", "lamp-007-2"),
            ("lamp-12345", "lamp-12345-2"),
            ("2", "2-2"),
            ("esp32", "esp32-2"),
        ] {
            assert_eq!(names(Form::Host, given, 2), [given, next]);
        }
    }

    /// There is always a next name: the numbers go round, and meet the given one again behind all others.
    #[test]
    fn the_names_go_round() {
        for given in ["lamp", "lamp-9998"] {
            let all = names(Form::Host, given, usize::from(LAST) + 1);
            assert_eq!(all.last().unwrap(), given);
            let mut each = all[1..].to_vec();
            each.sort();
            each.dedup();
            assert_eq!(each.len(), usize::from(LAST), "each once");
        }
        assert_eq!(
            names(Form::Host, "lamp-9998", 4)[1..],
            ["lamp-9999", "lamp", "lamp-2"]
        );
    }

    /// A label has 63 octets: the name gives way to its number, by whole letters.
    #[test]
    fn a_long_name_is_cut_for_its_number() {
        let long = "a".repeat(63);
        assert_eq!(names(Form::Host, &long, 2)[1], "a".repeat(61) + "-2");
        // Two octets a letter: 59 octets have room, which is within one.
        let long = "é".repeat(31);
        assert_eq!(names(Form::Service, &long, 2)[1], "é".repeat(29) + " (2)");
    }

    #[test]
    fn what_a_program_gives_is_checked() {
        for wrong in ["", "-a", "a-", "a.b", "a_b", "é"] {
            assert!(HostName::new(wrong).is_none(), "{wrong}");
        }
        assert!(HostName::new(&"a".repeat(64)).is_none());
        let kind = ServiceKind::new(
            "_http",
            oer_protocols_network_wire::dns::multicast::Over::Tcp,
        )
        .unwrap();
        let service = |name| Service::new(name, kind, 80, Texts::NONE);
        assert!(service("a\u{7F}").is_none() && service("").is_none());
        let host = HostName::new("lamp").unwrap();
        let [one, same, other] = ["Lamp", "LAMP", "Lamp 2"].map(|name| service(name).unwrap());
        assert!(Found::new(host, [one, same]).is_none());
        assert!(Found::new(host, [one, other]).is_some());
    }
}
