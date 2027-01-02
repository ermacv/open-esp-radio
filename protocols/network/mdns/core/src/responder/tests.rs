extern crate std;

use std::boxed::Box;
use std::format;
use std::string::{String, ToString as _};
use std::vec;
use std::vec::Vec;

use oer_protocols_network_wire::dns::multicast::{Label, Over, ServiceKind, Texts};

use super::*;
use crate::{HostName, Nobody, Service};

const MASK: Ipv4Address = Ipv4Address::new([255, 255, 255, 0]);
const PAGES: ServiceKind<'_> = match ServiceKind::new("_http", Over::Tcp) {
    Some(kind) => kind,
    None => panic!("a kind of service"),
};
const SHOWN: Service<'_> = match Service::new("Lamp", PAGES, 80, Texts::NONE) {
    Some(service) => service,
    None => panic!("a service"),
};
const LAMP: HostName<'_> = match HostName::new("lamp") {
    Some(name) => name,
    None => panic!("a name"),
};

type Lamp = Occupied<'static, Responder<'static, 1>>;

const fn address(last: u8) -> Ipv4Address {
    Ipv4Address::new([192, 0, 2, last])
}

const fn from(last: u8) -> To {
    To {
        address: address(last),
        port: PORT,
    }
}

fn at(millis: u64) -> Instant {
    Instant::from_micros(millis * 1000)
}

fn label(text: &str) -> Label<'_> {
    Label::new(text.as_bytes()).unwrap()
}

fn lamp(seed: u64) -> Lamp {
    Responder::place(
        Box::leak(Box::new_uninit()),
        Found::new(LAMP, [SHOWN]).unwrap(),
        seed,
    )
}

/// What goes until `until`, each with its time.
fn goes<const S: usize>(
    host: &mut Responder<'_, S>,
    from: Instant,
    until: Instant,
) -> Vec<(Instant, Vec<u8>)> {
    let mut all = Vec::new();
    let mut now = from;
    for _ in 0..10_000 {
        let mut room = vec![0; LONGEST];
        while let Some(out) = host.step(now, &mut room).unwrap() {
            assert_eq!(out.to, None);
            all.push((now, room[..out.length].to_vec()));
        }
        match host.deadline() {
            Some(next) if next <= until => {
                assert!(next > now, "what is due is done");
                now = next;
            }
            _ => return all,
        }
    }
    panic!("it never rests");
}

/// One that has its names since long, at 10 s, and has been silent for eight seconds.
fn standing() -> Lamp {
    let mut host = lamp(1);
    host.here(
        at(0),
        Some(Here {
            address: address(1),
            mask: MASK,
        }),
    );
    let started = goes(&mut host, at(0), at(10_000));
    assert_eq!(started.len(), 2 * 3 + 2);
    assert_eq!(name(&host), ("lamp".to_string(), Stands::Ours));
    host
}

fn name<const S: usize>(host: &Responder<'_, S>) -> (String, Stands) {
    let (label, stands) = host.host();
    (text(&label), stands)
}

fn text(label: &KeptLabel) -> String {
    String::from_utf8(label.label().octets().to_vec()).unwrap()
}

fn letter(readers: Readers, purpose: Purpose, write: impl FnOnce(&mut Letter<'_>)) -> Vec<u8> {
    let mut octets = vec![0; LONGEST];
    let mut letter = Letter::begin(&mut octets, readers).unwrap();
    write(&mut letter);
    let length = letter.finish(purpose);
    octets.truncate(length);
    octets
}

/// A question for `name`, of `kind` (255 is any), and 0x8000 in its class if an answer may go to the asker alone. `known` are
/// what its asker knows.
fn asks(names: &[(LocalName<'_>, u16, u16)], more: bool, known: &[(Record<'_>, Life)]) -> Vec<u8> {
    let of_names = letter(Readers::Hosts, Purpose::Asks, |letter| {
        for (name, _, _) in names {
            letter.ask(*name, Answer::ToAll).unwrap();
        }
        for (record, life) in known {
            letter.tell(Section::Answers, record, *life).unwrap();
        }
    });
    let mut octets = of_names;
    if more {
        octets[2] |= 2;
    }
    // The kinds and the classes, which a letter does not ask for, are put where its questions have theirs.
    let mut behind = 12;
    for (_, kind, class) in names {
        while octets[behind] != 0 && octets[behind] < 0xC0 {
            behind += 1 + usize::from(octets[behind]);
        }
        behind += if octets[behind] == 0 { 1 } else { 2 };
        octets[behind..behind + 2].copy_from_slice(&kind.to_be_bytes());
        octets[behind + 2..behind + 4].copy_from_slice(&class.to_be_bytes());
        behind += 4;
    }
    octets
}

fn tells(records: &[(Record<'_>, Life)]) -> Vec<u8> {
    letter(Readers::Hosts, Purpose::Tells, |letter| {
        for (record, life) in records {
            letter.tell(Section::Answers, record, *life).unwrap();
        }
    })
}

/// Another's question whose `name` is, with what it would say of it.
fn wants(name: LocalName<'_>, record: Record<'_>) -> Vec<u8> {
    letter(Readers::Hosts, Purpose::Asks, |letter| {
        letter.ask(name, Answer::ToTheAsker).unwrap();
        letter
            .tell(Section::Authorities, &record, record.life())
            .unwrap();
    })
}

const fn host_at(last: u8) -> Record<'static> {
    Record {
        name: HOST,
        data: Data::Address(address(last)),
    }
}

const HOST: LocalName<'static> = match Label::new(b"lamp") {
    Some(label) => LocalName::Host(label),
    None => panic!("a label"),
};
const LABEL: Label<'static> = match Label::new(b"Lamp") {
    Some(label) => label,
    None => panic!("a label"),
};
const SERVICE: LocalName<'static> = LocalName::Service(LABEL, PAGES);
const THERE: Record<'static> = Record {
    name: LocalName::Kind(PAGES),
    data: Data::There(SERVICE),
};
const HTTP: LocalName<'static> = LocalName::Kind(PAGES);

/// Whether `told` is this record, by its name too.
fn says(told: &Told<'_>, record: &Record<'_>) -> bool {
    told.is_of(&Sought::of(record.name)) && told.says(record)
}

/// Hand `octets` in: what goes to the sender alone.
fn hears<const S: usize>(
    host: &mut Responder<'_, S>,
    now: Instant,
    from: (To, Came),
    octets: &[u8],
) -> Option<Vec<u8>> {
    let mut room = vec![0; LONGEST];
    let out = host
        .input(now, from, octets, (&mut room, &mut Nobody))
        .unwrap()?;
    assert_eq!(out.to, Some(from.0));
    Some(room[..out.length].to_vec())
}

/// Which of its records a message has, by their kinds, section by section, and whether it asks.
fn kinds(message: &[u8]) -> (Vec<&'static str>, Vec<&'static str>) {
    let all = [
        ("A", host_at(1)),
        ("PTR", THERE),
        (
            "SRV",
            Record {
                name: SERVICE,
                data: Data::At {
                    host: label("lamp"),
                    port: 80,
                },
            },
        ),
        (
            "TXT",
            Record {
                name: SERVICE,
                data: Data::Texts(Texts::NONE),
            },
        ),
        (
            "KINDS",
            Record {
                name: LocalName::EveryKind,
                data: Data::There(HTTP),
            },
        ),
        (
            "-A",
            Record {
                name: HOST,
                data: Data::Only(Only::Address),
            },
        ),
        (
            "-SRV",
            Record {
                name: SERVICE,
                data: Data::Only(Only::Service),
            },
        ),
    ];
    let read = Message::parse(message).unwrap();
    let of = |section| {
        read.records()
            .filter(|told| told.section == section)
            .map(|told| {
                let found = all.iter().find(|(name, record)| {
                    says(&told, record)
                        || (name.starts_with('-')
                            && told.is_of(&Sought::of(record.name))
                            && told.is_of_its_kind(record))
                });
                found.expect("a record of ours").0
            })
            .collect()
    };
    (of(Section::Answers), of(Section::Additionals))
}

/// RFC 6762, 8.1 and 8.3: a wait of 250 ms at the most, three questions for each name 250 ms apart, each with what would be
/// said; then all that there is, and once more a second later; then silence.
#[test]
fn a_name_is_asked_for_three_times_and_told_twice() {
    let mut host = lamp(1);
    assert_eq!(host.deadline(), None, "it is nowhere");
    host.here(
        at(0),
        Some(Here {
            address: address(1),
            mask: MASK,
        }),
    );
    assert_eq!(name(&host).1, Stands::Asked);
    let all = goes(&mut host, at(0), at(3_600_000));
    let begins = all[0].0;
    assert!(begins < at(250));
    let times: Vec<_> = all
        .iter()
        .map(|(now, _)| now.saturating_duration_since(begins).as_micros() / 1000)
        .collect();
    assert_eq!(times, [0, 0, 250, 250, 500, 500, 750, 1750]);
    for (nth, (_, message)) in all[..6].iter().enumerate() {
        let read = Message::parse(message).unwrap();
        assert_eq!(read.purpose(), Purpose::Asks);
        let name = [HOST, SERVICE][nth % 2];
        let asked: Vec<_> = read.questions().collect();
        assert!(
            asked.len() == 1
                && asked[0].names(&Sought::of(name))
                && asked[0].answer == Answer::ToTheAsker
        );
        assert!(
            read.records()
                .all(|told| told.is_of(&Sought::of(name)) && told.section == Section::Authorities)
        );
        assert_eq!(read.records().count(), 1 + nth % 2);
    }
    for (_, message) in &all[6..] {
        assert_eq!(kinds(message).0, ["A", "PTR", "SRV", "TXT", "KINDS"]);
    }
    assert_eq!(host.deadline(), None);
    assert_eq!(text(&host.service(Index::FIRST).0), "Lamp");
}

/// RFC 6762, 8.1 and 9: whose name is another's asks for the next one, five seconds later; the other names go on. What came
/// before the first question says nothing.
#[test]
fn a_name_that_is_another_s_gives_way_to_the_next() {
    let mut host = lamp(1);
    host.here(
        at(0),
        Some(Here {
            address: address(1),
            mask: MASK,
        }),
    );
    let other = tells(&[(host_at(7), Life::OF_A_HOST)]);
    assert_eq!(
        hears(&mut host, at(0), (from(7), Came::ToTheGroup), &other),
        None
    );
    assert_eq!(name(&host).0, "lamp");
    let all = goes(&mut host, at(0), at(500));
    assert!(all.len() >= 2);
    // To us alone, as one who defends a name answers a question of ours.
    assert_eq!(
        hears(&mut host, at(500), (from(7), Came::ToUs), &other),
        None
    );
    assert_eq!(name(&host), ("lamp-2".to_string(), Stands::Asked));
    let rest = goes(&mut host, at(500), at(10_000));
    let next = rest.iter().find(|(_, message)| {
        let read = Message::parse(message).unwrap();
        read.questions()
            .any(|asked| asked.names(&Sought::of(LocalName::Host(label("lamp-2")))))
    });
    assert_eq!(next.unwrap().0, at(5500));
    assert_eq!(name(&host), ("lamp-2".to_string(), Stands::Ours));
    assert_eq!(text(&host.service(Index::FIRST).0), "Lamp");
    // The service says the host's name, and so nothing of it was told before that stood.
    let first = rest
        .iter()
        .find(|(_, message)| Message::parse(message).unwrap().purpose() == Purpose::Tells);
    assert_eq!(first.unwrap().0, at(6250));
}

/// Hosts that hear each other. Each message comes to all others 3 ms later, but what `lost` says.
struct Net {
    hosts: Vec<Lamp>,
    under_way: Vec<(Instant, usize, Option<To>, Vec<u8>)>,
    sent: Vec<(Instant, usize)>,
}

impl Net {
    fn new(hosts: u8) -> Self {
        let hosts = (1..=hosts).map(|last| {
            let mut host = lamp(u64::from(last));
            host.here(
                at(0),
                Some(Here {
                    address: address(last),
                    mask: MASK,
                }),
            );
            host
        });
        Self {
            hosts: hosts.collect(),
            under_way: Vec::new(),
            sent: Vec::new(),
        }
    }

    fn runs(&mut self, until: Instant, mut lost: impl FnMut() -> bool) {
        let mut now = at(0);
        for _ in 0..1_000_000 {
            for by in 0..self.hosts.len() {
                let mut room = vec![0; LONGEST];
                while let Some(out) = self.hosts[by].step(now, &mut room).unwrap() {
                    self.says(now, by, out, &room);
                }
            }
            let came = self.hosts.iter().filter_map(|host| host.deadline());
            let next = came.chain(self.under_way.iter().map(|one| one.0)).min();
            now = match next {
                Some(next) if next <= until => next.max(now),
                _ => return,
            };
            let (here, rest) = core::mem::take(&mut self.under_way)
                .into_iter()
                .partition(|one| one.0 <= now);
            self.under_way = rest;
            for (_, by, to, octets) in here {
                for hearer in 0..self.hosts.len() {
                    let own = address(u8::try_from(hearer).unwrap() + 1);
                    if to.is_some_and(|to| to.address != own) || (hearer != by && lost()) {
                        continue;
                    }
                    let came = if to.is_some() {
                        Came::ToUs
                    } else {
                        Came::ToTheGroup
                    };
                    let who = from(u8::try_from(by).unwrap() + 1);
                    let mut room = vec![0; LONGEST];
                    if let Some(out) = self.hosts[hearer]
                        .input(now, (who, came), &octets, (&mut room, &mut Nobody))
                        .unwrap()
                    {
                        self.says(now, hearer, out, &room);
                    }
                }
            }
        }
        panic!("they never rest");
    }

    fn says(&mut self, now: Instant, by: usize, out: Out, room: &[u8]) {
        self.sent.push((now, by));
        let then = now.saturating_add(Duration::from_millis(3));
        self.under_way
            .push((then, by, out.to, room[..out.length].to_vec()));
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .hosts
            .iter()
            .map(|host| {
                let (name, stands) = name(host);
                assert_eq!(stands, Stands::Ours);
                name
            })
            .collect();
        names.sort();
        names
    }
}

/// RFC 6762, 8.2: of two that ask for a name at one time the one with the later data has it, and the other finds that out as
/// it asks again.
#[test]
fn of_two_at_once_the_later_data_has_the_name() {
    let mut net = Net::new(2);
    net.runs(at(60_000), || false);
    assert_eq!(name(&net.hosts[1]).0, "lamp");
    assert_eq!(name(&net.hosts[0]).0, "lamp-2");
}

/// Whoever begins with one name, and where the air loses a tenth: each has another name in the end, and then all are silent.
#[test]
fn many_of_one_name_part_it_among_them() {
    for seed in 0..40 {
        let mut chance = Chance::of(seed);
        let mut net = Net::new(6);
        let losses = if seed % 2 == 0 { 0 } else { u64::MAX / 10 };
        net.runs(at(600_000), || chance.next() < losses);
        let mut names = net.names();
        names.dedup();
        if losses == 0 {
            assert_eq!(
                names,
                ["lamp", "lamp-2", "lamp-3", "lamp-4", "lamp-5", "lamp-6"],
                "{seed}"
            );
        }
        assert_eq!(names.len(), 6, "{seed}");
        assert!(net.hosts.iter().all(|host| host.deadline().is_none()));
        assert!(net.sent.last().unwrap().0 < at(300_000));
    }
}

/// RFC 6762, 6: a record that is ours alone goes at once, and then once a second, however many ask.
#[test]
fn a_record_goes_to_the_group_once_a_second() {
    let mut host = standing();
    let mut all = Vec::new();
    for millis in (10_000..13_000).step_by(10) {
        let asked = asks(&[(HOST, 1, 1)], false, &[]);
        let who = from(u8::try_from(2 + millis % 200).unwrap());
        assert_eq!(
            hears(&mut host, at(millis), (who, Came::ToTheGroup), &asked),
            None
        );
        all.extend(goes(&mut host, at(millis), at(millis)));
    }
    let times: Vec<_> = all.iter().map(|(now, _)| now.as_micros() / 1000).collect();
    assert_eq!(times, [10_000, 11_000, 12_000]);
    assert_eq!(kinds(&all[0].1), (vec!["A"], vec!["-A"]));
}

/// RFC 6762, 6 and 6.3, and RFC 6763, 12: what others may have too waits 20 to 120 ms, and has beside it what is asked for
/// next. Of two questions the answers go together.
#[test]
fn a_shared_record_waits_by_chance_and_brings_what_is_asked_next() {
    let mut waits = Vec::new();
    for seed in 0..50 {
        let mut host = standing();
        host.chance = Chance::of(seed);
        let asked = asks(&[(HTTP, 12, 1)], false, &[]);
        assert_eq!(
            hears(&mut host, at(20_000), (from(2), Came::ToTheGroup), &asked),
            None
        );
        let [(when, message)] = &goes(&mut host, at(20_000), at(30_000))[..] else {
            panic!("one message");
        };
        assert_eq!(kinds(message), (vec!["PTR"], vec!["A", "-A", "SRV", "TXT"]));
        waits.push(when.saturating_duration_since(at(20_000)));
    }
    waits.sort();
    assert!(waits[0] >= Duration::from_millis(20) && waits[49] < Duration::from_millis(120));
    assert!(waits[0] < Duration::from_millis(40) && waits[49] > Duration::from_millis(100));

    let mut host = standing();
    let both = asks(&[(HOST, 1, 1), (HTTP, 12, 1)], false, &[]);
    assert_eq!(
        hears(&mut host, at(20_000), (from(2), Came::ToTheGroup), &both),
        None
    );
    let all = goes(&mut host, at(20_000), at(30_000));
    assert_eq!(all.len(), 1);
    assert_eq!(kinds(&all[0].1).0, ["A", "PTR"]);
    assert!(all[0].0 >= at(20_020));
}

/// RFC 6762, 7.1 and 7.2: who knows an answer gets none, if it holds for half of its life yet; what he knows may follow in
/// another message, and then another who waits too has it all the same.
#[test]
fn what_an_asker_knows_is_not_told() {
    let group = |who| (from(who), Came::ToTheGroup);
    let question = [(HTTP, 12, 1)];
    let mut host = standing();
    hears(
        &mut host,
        at(20_000),
        group(2),
        &asks(&question, false, &[(THERE, Life::OF_ANOTHER)]),
    );
    assert_eq!(goes(&mut host, at(20_000), at(30_000)), []);
    hears(
        &mut host,
        at(20_000),
        group(2),
        &asks(&question, false, &[(THERE, Life::OF_A_HOST)]),
    );
    assert_eq!(goes(&mut host, at(20_000), at(30_000)).len(), 1);

    hears(&mut host, at(40_000), group(2), &asks(&question, true, &[]));
    let first = host.deadline().unwrap();
    assert!(first >= at(40_400) && first < at(40_500));
    hears(
        &mut host,
        at(40_001),
        group(2),
        &asks(&[], false, &[(THERE, Life::OF_ANOTHER)]),
    );
    assert_eq!(host.deadline(), None);

    hears(&mut host, at(50_000), group(2), &asks(&question, true, &[]));
    hears(&mut host, at(50_000), group(3), &asks(&question, true, &[]));
    hears(
        &mut host,
        at(50_001),
        group(2),
        &asks(&[], false, &[(THERE, Life::OF_ANOTHER)]),
    );
    assert_eq!(goes(&mut host, at(50_001), at(60_000)).len(), 1);
    // RFC 6762, 7.4: and what another told meanwhile is told.
    hears(
        &mut host,
        at(70_000),
        group(2),
        &asks(&question, false, &[]),
    );
    hears(
        &mut host,
        at(70_001),
        group(3),
        &tells(&[(THERE, Life::OF_ANOTHER)]),
    );
    assert_eq!(goes(&mut host, at(70_001), at(80_000)), []);
}

/// RFC 6762, 5.4, 5.5 and 11.
#[test]
fn an_asker_alone_is_answered_alone_where_the_group_had_it_of_late() {
    let mut host = standing();
    let asked = asks(&[(HOST, 1, 0x8001)], false, &[]);
    let answer = hears(&mut host, at(20_000), (from(2), Came::ToTheGroup), &asked).unwrap();
    assert_eq!(kinds(&answer), (vec!["A"], vec!["-A"]));
    assert_eq!(host.deadline(), None);
    // Told last at some 1 900 ms: a quarter of 120 s later the group has it again.
    assert_eq!(
        hears(&mut host, at(40_000), (from(2), Came::ToTheGroup), &asked),
        None
    );
    assert_eq!(goes(&mut host, at(40_000), at(41_000)).len(), 1);

    let plain = asks(&[(HOST, 1, 1)], false, &[]);
    assert!(hears(&mut host, at(41_000), (from(2), Came::ToUs), &plain).is_some());
    let stranger = To {
        address: Ipv4Address::new([198, 51, 100, 7]),
        port: PORT,
    };
    assert_eq!(
        hears(&mut host, at(41_000), (stranger, Came::ToUs), &plain),
        None
    );
    assert_eq!(
        host.deadline(),
        None,
        "a question from elsewhere to us alone is nobody's"
    );
    // One to the group is of this link, and its answer goes to the group.
    assert_eq!(
        hears(&mut host, at(50_000), (stranger, Came::ToTheGroup), &asked),
        None
    );
    assert_eq!(goes(&mut host, at(50_000), at(51_000)).len(), 1);
}

/// RFC 6762, 6.7: by its number, with its question, and nothing of it is believed for longer than ten seconds.
#[test]
fn one_who_asks_as_of_a_server_is_answered_as_by_one() {
    let mut host = standing();
    let mut asked = asks(&[(SERVICE, 33, 1)], false, &[]);
    asked[..2].copy_from_slice(&[0x12, 0x34]);
    let who = To {
        address: address(2),
        port: 40_000,
    };
    let answer = hears(&mut host, at(20_000), (who, Came::ToTheGroup), &asked).unwrap();
    let read = Message::parse(&answer).unwrap();
    assert_eq!(
        (read.id(), read.purpose(), read.questions().count()),
        (0x1234, Purpose::Tells, 1)
    );
    assert_eq!(kinds(&answer), (vec!["SRV"], vec!["A", "-A"]));
    assert!(
        read.records()
            .all(|told| told.life <= Life::OF_ONE_ANSWER && told.whose == Whose::Shared)
    );
    assert_eq!(host.deadline(), None);
}

/// RFC 6762, 6.1: for a name of ours the host says that there is no such record, and of another's name nothing.
#[test]
fn what_there_is_not_is_said_of_our_names_alone() {
    let mut host = standing();
    for (name, kind, says) in [(HOST, 28, "-A"), (SERVICE, 1, "-SRV")] {
        hears(
            &mut host,
            at(20_000),
            (from(2), Came::ToTheGroup),
            &asks(&[(name, kind, 1)], false, &[]),
        );
        let all = goes(&mut host, at(20_000), at(21_000));
        assert_eq!(all.len(), 1);
        assert_eq!(kinds(&all[0].1).0, [says]);
    }
    for name in [
        LocalName::Host(label("other")),
        LocalName::Service(label("Other"), PAGES),
    ] {
        hears(
            &mut host,
            at(30_000),
            (from(2), Came::ToTheGroup),
            &asks(&[(name, 28, 1)], false, &[]),
        );
    }
    // No other service of its kind is ours to deny.
    hears(
        &mut host,
        at(30_000),
        (from(2), Came::ToTheGroup),
        &asks(&[(HTTP, 16, 1)], false, &[]),
    );
    assert_eq!(host.deadline(), None);
    // What is asked for by "any" has all that there is.
    hears(
        &mut host,
        at(40_000),
        (from(2), Came::ToTheGroup),
        &asks(&[(SERVICE, 255, 1)], false, &[]),
    );
    assert_eq!(
        kinds(&goes(&mut host, at(40_000), at(41_000))[0].1).0,
        ["SRV", "TXT"]
    );
}

/// RFC 6762, 6 and 8.1: who wants a name of ours hears at once that it is, and however loud he is we are no louder than one
/// message each 250 ms, alone or to the group.
#[test]
fn a_name_is_defended_at_once_and_not_louder_than_four_times_a_second() {
    let mut host = standing();
    let wants = wants(HOST, host_at(9));
    let answer = hears(&mut host, at(20_000), (from(9), Came::ToTheGroup), &wants).unwrap();
    assert_eq!(kinds(&answer).0, ["A"]);
    assert_eq!(name(&host), ("lamp".to_string(), Stands::Ours));
    let mut all = vec![at(20_000)];
    for millis in 20_001..25_000 {
        let alone = hears(&mut host, at(millis), (from(9), Came::ToTheGroup), &wants);
        all.extend(alone.map(|_| at(millis)));
        all.extend(
            goes(&mut host, at(millis), at(millis))
                .into_iter()
                .map(|(now, _)| now),
        );
    }
    // Each way by itself has 250 ms between two.
    assert!(all.len() <= 2 * 21, "{}", all.len());
    assert!(all.len() >= 20);
}

/// RFC 6762, 9: another says our name with other data. It is asked for again, and where nobody defends it, it is ours as
/// before. The same data, and what is taken back, are no such thing.
#[test]
fn a_name_that_another_tells_is_asked_for_again() {
    let mut host = standing();
    for record in [(host_at(1), Life::OF_A_HOST), (host_at(7), Life::GONE)] {
        hears(
            &mut host,
            at(20_000),
            (from(7), Came::ToTheGroup),
            &tells(&[record]),
        );
        assert_eq!(name(&host).1, Stands::Ours);
    }
    let changes = host.changes();
    hears(
        &mut host,
        at(20_000),
        (from(7), Came::ToTheGroup),
        &tells(&[(host_at(7), Life::OF_A_HOST)]),
    );
    assert_eq!(name(&host), ("lamp".to_string(), Stands::Asked));
    assert_ne!(host.changes(), changes);
    // No word of it goes meanwhile.
    hears(
        &mut host,
        at(20_000),
        (from(2), Came::ToTheGroup),
        &asks(&[(HOST, 1, 1)], false, &[]),
    );
    let all = goes(&mut host, at(20_000), at(30_000));
    assert_eq!(
        all.iter()
            .filter(|(_, message)| Message::parse(message).unwrap().purpose() == Purpose::Asks)
            .count(),
        3
    );
    assert_eq!(name(&host), ("lamp".to_string(), Stands::Ours));
}

/// One who says that he has each name that we try: a new one each five seconds and some, whose count goes on, and no more than
/// that is heard of us.
#[test]
fn one_who_takes_every_name_makes_no_noise_of_us() {
    let mut host = lamp(1);
    host.here(
        at(0),
        Some(Here {
            address: address(1),
            mask: MASK,
        }),
    );
    let (mut now, mut sent) = (at(0), 0);
    while let Some(next) = host.deadline().filter(|next| *next < at(600_000)) {
        now = next;
        for (_, message) in goes(&mut host, now, now) {
            sent += 1;
            let read = Message::parse(&message).unwrap();
            let (taken, _) = host.host();
            let taken = LocalName::Host(taken.label());
            if read
                .questions()
                .any(|asked| asked.names(&Sought::of(taken)))
            {
                let record = Record {
                    name: taken,
                    data: Data::Address(address(66)),
                };
                let his = tells(&[(record, Life::OF_A_HOST)]);
                hears(&mut host, now, (from(66), Came::ToTheGroup), &his);
            }
        }
    }
    assert!(now > at(590_000));
    // One question for each name, and the service's three.
    assert!((115..=125).contains(&sent), "{sent}");
    let (name, stands) = name(&host);
    assert_eq!(stands, Stands::Asked);
    assert!(name.strip_prefix("lamp-").unwrap().parse::<u32>().unwrap() > 110);
}

/// RFC 6762, 10.1: what the group had is taken back, no sooner than it may have it again, and then nothing more goes.
#[test]
fn a_host_that_goes_takes_back_what_it_told() {
    let mut host = standing();
    hears(
        &mut host,
        at(20_000),
        (from(2), Came::ToTheGroup),
        &asks(&[(HOST, 1, 1)], false, &[]),
    );
    assert_eq!(goes(&mut host, at(20_000), at(20_000)).len(), 1);
    host.end(at(20_100));
    assert!(!host.is_over());
    let all = goes(&mut host, at(20_100), at(90_000));
    let times: Vec<_> = all.iter().map(|(now, _)| now.as_micros() / 1000).collect();
    assert_eq!(times, [20_100, 21_000]);
    for (_, message) in &all {
        assert!(
            Message::parse(message)
                .unwrap()
                .records()
                .all(|told| told.life == Life::GONE)
        );
    }
    assert_eq!(kinds(&all[0].1).0, ["PTR", "SRV", "TXT", "KINDS"]);
    assert_eq!(kinds(&all[1].1).0, ["A", "-A"]);
    assert!(host.is_over());
    assert_eq!(
        hears(
            &mut host,
            at(90_000),
            (from(2), Came::ToUs),
            &asks(&[(HOST, 1, 1)], false, &[])
        ),
        None
    );
    assert_eq!(host.deadline(), None);

    // One that told nothing yet says nothing.
    let mut host = lamp(1);
    host.here(
        at(0),
        Some(Here {
            address: address(1),
            mask: MASK,
        }),
    );
    goes(&mut host, at(0), at(300));
    host.end(at(300));
    assert_eq!(goes(&mut host, at(300), at(10_000)), []);
    assert!(host.is_over());
}

/// Another address or another link may have other neighbors: all begins anew, and no word of the old address goes (RFC 6762,
/// 8 and 8.4).
#[test]
fn a_host_that_is_elsewhere_begins_anew() {
    let mut host = standing();
    hears(
        &mut host,
        at(20_000),
        (from(2), Came::ToTheGroup),
        &asks(&[(HOST, 1, 1)], false, &[]),
    );
    host.here(at(20_000), None);
    assert_eq!((host.deadline(), name(&host).1), (None, Stands::Asked));
    let mut room = vec![0; LONGEST];
    assert_eq!(host.step(at(20_000), &mut room), Ok(None));
    host.here(
        at(30_000),
        Some(Here {
            address: address(5),
            mask: MASK,
        }),
    );
    let all = goes(&mut host, at(30_000), at(40_000));
    assert_eq!(all.len(), 8);
    let read = Message::parse(&all[7].1).unwrap();
    assert!(read.records().any(|told| says(&told, &host_at(5))));
    assert!(!read.records().any(|told| says(&told, &host_at(1))));
}

/// RFC 6762, 6 and 11; and our own words, which an access point may send back.
#[test]
fn what_is_no_word_for_us_changes_nothing() {
    let mut host = standing();
    let his = tells(&[(host_at(7), Life::OF_A_HOST)]);
    let another_port = To {
        port: 5354,
        ..from(7)
    };
    for (who, came) in [
        (another_port, Came::ToTheGroup),
        (from(1), Came::ToTheGroup),
        // To us alone, and we asked nothing.
        (from(7), Came::ToUs),
    ] {
        assert_eq!(hears(&mut host, at(20_000), (who, came), &his), None);
        assert_eq!(name(&host).1, Stands::Ours);
    }
    assert_eq!(
        hears(
            &mut host,
            at(20_000),
            (from(7), Came::ToTheGroup),
            &[1, 2, 3]
        ),
        None
    );
    assert_eq!(host.deadline(), None);
    let mut short = [0; 100];
    assert_eq!(host.step(at(0), &mut short), Err(NoRoom));
    assert_eq!(
        host.input(
            at(0),
            (from(7), Came::ToTheGroup),
            &his,
            (&mut short, &mut Nobody)
        ),
        Err(NoRoom)
    );
}

/// More than a message has goes in several, each record once; and one service speaks for a kind that two are of.
#[test]
fn what_has_no_room_goes_in_the_next_message() {
    let long: &'static str = Box::leak("x".repeat(250).into_boxed_str());
    let texts: &'static [&'static str] = Box::leak(Box::new([long, &long[..140]]));
    let texts = Texts::new(texts).unwrap();
    let services =
        ["a", "b", "c", "d", "e", "f"].map(|name| Service::new(name, PAGES, 80, texts).unwrap());
    let mut host = Responder::place(
        Box::leak(Box::new_uninit()),
        Found::new(LAMP, services).unwrap(),
        3,
    );
    host.here(
        at(0),
        Some(Here {
            address: address(1),
            mask: MASK,
        }),
    );
    let all = goes(&mut host, at(0), at(10_000));
    let told: Vec<_> = all
        .iter()
        .filter(|(_, message)| Message::parse(message).unwrap().purpose() == Purpose::Tells)
        .collect();
    let first: Vec<_> = told
        .iter()
        .take_while(|(now, _)| *now == told[0].0)
        .collect();
    assert!(first.len() > 1);
    let answers = |message: &[u8]| {
        assert!(message.len() <= LONGEST);
        let read = Message::parse(message).unwrap();
        let answers = read
            .records()
            .filter(|told| told.section == Section::Answers);
        answers.count()
    };
    let records: usize = first.iter().map(|(_, message)| answers(message)).sum();
    assert_eq!(records, 1 + 6 * 3 + 1);
    assert_eq!(told.len(), 2 * first.len());
}

/// Who asks as of a server and says that he is of another network gets no answer, nor does the group: whoever is on the link
/// could have us send to any address.
#[test]
fn nothing_goes_to_another_network() {
    let mut host = standing();
    let asked = asks(&[(HOST, 1, 1)], false, &[]);
    for address in [[198, 51, 100, 7], [192, 0, 3, 1]] {
        let who = To {
            address: Ipv4Address::new(address),
            port: 40_000,
        };
        for came in [Came::ToTheGroup, Came::ToUs] {
            assert_eq!(hears(&mut host, at(20_000), (who, came), &asked), None);
        }
    }
    assert_eq!(host.deadline(), None);
    let near = To {
        port: 40_000,
        ..from(2)
    };
    assert!(hears(&mut host, at(20_000), (near, Came::ToTheGroup), &asked).is_some());
}

/// Of a message that has more for us than somebody means the first is read, and what an asker knows of it.
#[test]
fn a_message_that_says_one_thing_again_and_again_is_answered_once() {
    let mut host = standing();
    let asked = [(HOST, 1, 1); 100];
    hears(
        &mut host,
        at(20_000),
        (from(2), Came::ToTheGroup),
        &asks(&asked, false, &[]),
    );
    assert_eq!(goes(&mut host, at(20_000), at(30_000)).len(), 1);
    // Behind as many as we have records one more is not read.
    let mut more = vec![(HOST, 1, 1); 7];
    more.push((HTTP, 12, 1));
    hears(
        &mut host,
        at(40_000),
        (from(2), Came::ToTheGroup),
        &asks(&more, false, &[]),
    );
    assert_eq!(
        kinds(&goes(&mut host, at(40_000), at(50_000))[0].1).0,
        ["A"]
    );
}

/// RFC 6762, 7.1: a name of a kind is many hosts', and ours may stand behind any number of theirs.
#[test]
fn what_an_asker_knows_of_us_stands_behind_what_he_knows_of_others() {
    for others in [7, 30] {
        let labels: Vec<_> = (0..others).map(|nth| format!("Another {nth}")).collect();
        let mut known: Vec<_> = labels.iter().map(|other| there_is(other)).collect();
        for (answers, last) in [(1, None), (0, Some((THERE, Life::OF_ANOTHER)))] {
            known.extend(last);
            let mut host = standing();
            hears(
                &mut host,
                at(20_000),
                (from(2), Came::ToTheGroup),
                &asks(&[(HTTP, 12, 1)], false, &known),
            );
            let all = goes(&mut host, at(20_000), at(30_000));
            assert_eq!(all.len(), answers, "behind {others}");
        }
    }
}

/// RFC 6762, 9: and so may the word of one who has our name.
#[test]
fn a_name_that_another_tells_behind_many_services_is_asked_for_again() {
    for others in [7, 30] {
        let labels: Vec<_> = (0..others).map(|nth| format!("Another {nth}")).collect();
        let mut told: Vec<_> = labels.iter().map(|other| there_is(other)).collect();
        for (stands, last) in [
            (Stands::Ours, None),
            (Stands::Asked, Some((host_at(7), Life::OF_A_HOST))),
        ] {
            told.extend(last);
            let mut host = standing();
            hears(
                &mut host,
                at(20_000),
                (from(7), Came::ToTheGroup),
                &tells(&told),
            );
            assert_eq!(name(&host).1, stands, "behind {others}");
        }
    }
}

/// A name that comes to the number of ours and is another was made so, and what stands behind it is not read.
#[test]
fn a_record_made_to_look_like_ours_ends_the_reading() {
    let every_kind = b"\x09_services\x07_dns-sd\x04_udp\x05local\x00";
    // The second comes to what the first does.
    let ours: &[u8] = b"\x05_http\x04_tcp\x05local\x00";
    let alike: &[u8] = b"\x05_http\x04_tcp\x07avyuuad\x00";
    for (known, answers) in [(&[ours][..], 0), (&[alike, ours][..], 1)] {
        let count = u8::try_from(known.len()).unwrap();
        let mut message = vec![0, 0, 0, 0, 0, 1, 0, count, 0, 0, 0, 0];
        message.extend(every_kind);
        message.extend([0, 12, 0, 1]);
        for name in known {
            message.extend([0xC0, 12, 0, 12, 0, 1, 0, 0, 0x11, 0x94, 0]);
            message.push(u8::try_from(name.len()).unwrap());
            message.extend(*name);
        }
        let mut host = standing();
        hears(&mut host, at(20_000), (from(2), Came::ToTheGroup), &message);
        assert_eq!(goes(&mut host, at(20_000), at(30_000)).len(), answers);
    }
}

/// Another's service of our kind.
fn there_is(other: &str) -> (Record<'_>, Life) {
    let LocalName::Kind(kind) = HTTP else {
        panic!("a kind");
    };
    let data = Data::There(LocalName::Service(label(other), kind));
    (Record { name: HTTP, data }, Life::OF_ANOTHER)
}
