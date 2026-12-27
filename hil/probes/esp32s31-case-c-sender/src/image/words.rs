//! MEASURE (768): words that the host names, and the baseband's CCA counter.
use super::{Timer, service, wait_micros};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, hold};
use service::{
    BankEnds, CcaCounted, CcaWindow, Of, Replay, Replayed, Seen, Survey, Surveyed, Watch, Watched,
    Words, WordsAre,
};

fn at(of: Of, offset: u16) -> Option<usize> {
    let (base, octets) = match of {
        Of::Mac => (0x2010_4000, 0x2000),
        Of::Bb => (0x2010_7000, 0x1000),
        Of::Syscon => (0x2010_9c00, 0x34),
    };
    (offset < octets && offset.is_multiple_of(4)).then(|| base + usize::from(offset))
}

fn read(at: usize) -> u32 {
    #[expect(unsafe_code, reason = "MEASURE: a word read whole")]
    // SAFETY: a word of `WIFI_MAC` or `WIFI_BB`, whose clocks are on while the run is up.
    unsafe {
        core::ptr::with_exposed_provenance::<u32>(at).read_volatile()
    }
}

fn write(at: usize, value: u32) {
    #[expect(unsafe_code, reason = "MEASURE: a word that the host names")]
    // SAFETY: a word of `WIFI_MAC` or `WIFI_BB`, whose clocks are on while the run is up; the radio
    // level's one task alone calls this.
    unsafe {
        core::ptr::with_exposed_provenance_mut::<u32>(at).write_volatile(value);
    }
}

/// The host's words written, then read.
pub(super) fn words(request: &Words) -> WordsAre {
    let mut words = heapless::Vec::new();
    if request
        .writes
        .iter()
        .any(|(of, offset, _)| at(*of, *offset).is_none())
        || request
            .reads
            .iter()
            .any(|(of, offset)| at(*of, *offset).is_none())
    {
        return WordsAre::NoSuchWord;
    }
    for (at, value) in request
        .writes
        .iter()
        .filter_map(|(of, offset, value)| Some((at(*of, *offset)?, *value)))
    {
        write(at, value);
    }
    for at in request
        .reads
        .iter()
        .filter_map(|(of, offset)| at(*of, *offset))
    {
        // As many words fit as offsets.
        let _fits = words.push(read(at));
    }
    WordsAre::Read(words)
}

/// The words of `request`'s mask, read again and again; nothing is written.
pub(super) async fn survey(timer: &impl Timer, request: Survey) -> Surveyed {
    let mut places = heapless::Vec::<usize, { service::SURVEYED }>::new();
    for word in (0..32_u16).filter(|word| request.mask >> word & 1 != 0) {
        let Some(place) = at(request.of, request.first.saturating_add(4 * word)) else {
            return Surveyed::NoSuchWord;
        };
        // As many words fit as the mask has bits.
        let _fits = places.push(place);
    }
    let mut seen = heapless::Vec::<(Seen, u32), { service::SURVEYED }>::new();
    for place in &places {
        let first = read(*place);
        let one = Seen {
            first,
            and: first,
            or: first,
            changes: 0,
        };
        let _fits = seen.push((one, first));
    }
    for _ in 1..request.rounds {
        wait_micros(timer, request.pause_micros.into()).await;
        for (place, (seen, last)) in places.iter().zip(&mut seen) {
            let is = read(*place);
            seen.and &= is;
            seen.or |= is;
            seen.changes = seen.changes.saturating_add(u16::from(is != *last));
            *last = is;
        }
    }
    Surveyed::Read(seen.iter().map(|(seen, _)| *seen).collect())
}

/// One word, its bits counted; nothing is written.
pub(super) async fn watch(timer: &impl Timer, request: Watch) -> Watched {
    let Some(place) = at(request.of, request.at) else {
        return Watched::NoSuchWord;
    };
    let (mut ones, mut min, mut max, mut changes) = ([0_u16; 32], u32::MAX, 0, 0_u16);
    let mut last = read(place);
    for _ in 0..request.rounds {
        wait_micros(timer, request.pause_micros.into()).await;
        let is = read(place);
        for (bit, ones) in ones.iter_mut().enumerate() {
            *ones = ones.saturating_add((is >> bit & 1) as u16);
        }
        min = min.min(is);
        max = max.max(is);
        changes = changes.saturating_add(u16::from(is != last));
        last = is;
    }
    Watched::Read {
        ones,
        min,
        max,
        changes,
    }
}

const CONTROL: usize = 0x2010_7c58;
const RESULTS: [usize; 8] = [
    0x2010_7c5c,
    0x2010_7c60,
    0x2010_7c64,
    0x2010_7c68,
    0x2010_4e2c,
    0x2010_4e38,
    0x2010_4e48,
    0x2010_4e5c,
];
/// SOURCE(esp32s31): complete rev0 ROM `phy_set_cca_cnt` and `phy_get_cca_cnt`.
const WINDOW: u32 = 0x07ff_ffff;
const FLAG: u32 = 1 << 27;

/// One window: its length, its control bits, its flag awaited.
pub(super) async fn cca_window(timer: &impl Timer, request: CcaWindow) -> CcaCounted {
    // The control bits down, the length, then the bits: two edges as the ROM's.
    let kept = read(CONTROL) & !(WINDOW | 3 << 27);
    write(CONTROL, kept | request.window & WINDOW);
    write(
        CONTROL,
        read(CONTROL) | u32::from(request.control & 3) << 27,
    );
    let began = timer.now();
    let begun = RESULTS.map(read);
    let micros = loop {
        let span = crate::own_run::micros_between(began, timer.now());
        if read(RESULTS[0]) & FLAG != 0 {
            break Some(span);
        }
        if span >= request.bound_micros {
            break None;
        }
        wait_micros(timer, 50).await;
    };
    CcaCounted::Counted {
        micros,
        begun,
        ended: RESULTS.map(read),
    }
}

const MAC: usize = 0x2010_4000;
const QUEUE_STATE_CLEAR: usize = MAC + 0xcb0;
const QUEUE_STATE: usize = MAC + 0xcb4;
const COMPLETE_CLEAR: usize = MAC + 0xcb8;
const COMPLETE_STATE: usize = MAC + 0xcbc;
const CCA_CONTROL: usize = MAC + 0xc5c;
const RAW: usize = MAC + 0xc44;
const CLEAR: usize = MAC + 0xc4c;
/// TX_COMPLETE, TX_QUEUE_COLLISION and TX_TIMEOUT.
const CAUSES: [u32; 3] = [1 << 7, 1 << 8, 1 << 19];
const VALID_AND_ENABLE: u32 = 3 << 30;

/// The control words of queue `queue`: PROTECTION, QUEUE_CONTROL, CONFIG, CONTROL.
fn control(queue: u8) -> usize {
    MAC + 0xd64 - 16 * usize::from(queue)
}

/// Its 31 words of the vector.
fn vector(queue: u8) -> usize {
    MAC + 0x14d8 - 124 * usize::from(queue)
}

struct Lane {
    bank: service::Bank,
    ends: BankEnds,
    ended: bool,
}

/// The template's words, read once.
struct Bank {
    control: [u32; 4],
    vector: [u32; 27],
}

impl Bank {
    fn read(from: u8) -> Self {
        let (at, words) = (control(from), vector(from));
        Self {
            control: core::array::from_fn(|word| read(at + 4 * word)),
            vector: core::array::from_fn(|word| read(words + 4 * word)),
        }
    }

    fn write(&self, request: &Replay, bank: service::Bank) {
        let (at, words) = (control(bank.queue), vector(bank.queue));
        let [protection, queue, config, head] = self.control;
        write(at + 12, head & !VALID_AND_ENABLE);
        write(
            at,
            protection & !request.protection.0 | request.protection.1,
        );
        write(at + 4, queue);
        let mut config = config & !(0x0fff | 0x3ff << 12 | 0xf << 24)
            | u32::from(request.lifetime_tu & 0xfff)
            | u32::from(bank.backoff & 0x3ff) << 12
            | u32::from(bank.aifsn & 0xf) << 24;
        if let Some(interface) = request.interface {
            config = config & !(3 << 22) | u32::from(interface & 3) << 22;
        }
        write(at + 8, config);
        for (word, value) in self.vector.iter().enumerate() {
            // What software programs: up to +0x48, and ALTERNATE at +0x68.
            if word > 18 && word != 26 {
                continue;
            }
            let value = match word {
                0 => value & !request.plcp1.0 | request.plcp1.1,
                10 => value & !request.power.0 | request.power.1,
                _ => *value,
            };
            write(words + 4 * word, value);
        }
    }
}

/// CCA_CONTROL.FORCE: three holds the channel busy for the MAC.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Channel {
    Held,
    Free,
}

fn channel(channel: Channel) {
    write(
        CCA_CONTROL,
        read(CCA_CONTROL) & !(3 << 30) | if channel == Channel::Held { 3 << 30 } else { 0 },
    );
}

fn events(queue: u8) -> (bool, bool, bool) {
    let state = read(QUEUE_STATE);
    let bit = 1_u32 << (queue & 7);
    (
        read(COMPLETE_STATE) & bit != 0,
        state & bit != 0,
        state & bit << 16 != 0,
    )
}

fn acknowledge(queue: u8) {
    let bit = 1_u32 << (queue & 7);
    write(QUEUE_STATE_CLEAR, bit | bit << 16);
    write(COMPLETE_CLEAR, bit);
}

/// The bank taken back, whatever it does: as the port's take-back does.
fn stop(queue: u8, counter: &impl SettleCounter) {
    channel(Channel::Held);
    hold(Settle::new(
        oer_ip_espressif_wifi_mac_block::MAC_TX_ABORT_SETTLE,
        counter,
    ));
    let at = control(queue) + 12;
    write(at, read(at) & !VALID_AND_ENABLE);
    channel(Channel::Free);
    acknowledge(queue);
}

const BOUND_MICROS: u32 = 60_000;

/// The template on the queues that the host names.
pub(super) async fn replay(timer: &(impl Timer + SettleCounter), request: &Replay) -> Replayed {
    let known = |queue: u8| queue < 8;
    if !known(request.from)
        || !known(request.to.queue)
        || request
            .against
            .is_some_and(|other| !known(other.queue) || other.queue == request.to.queue)
    {
        return Replayed::NoSuchQueue;
    }
    let bank = Bank::read(request.from);
    let lane = |bank| Lane {
        bank,
        ends: BankEnds::default(),
        ended: false,
    };
    let mut lanes = [Some(lane(request.to)), request.against.map(lane)];
    for repeat in 0..request.repeats {
        channel(Channel::Held);
        write(CLEAR, CAUSES[0] | CAUSES[1] | CAUSES[2]);
        for lane in lanes.iter_mut().flatten() {
            lane.ended = false;
            acknowledge(lane.bank.queue);
            bank.write(request, lane.bank);
        }
        match request.clears {
            service::Clears::Before => {}
            service::Clears::Behind => {}
            service::Clears::Later => wait_micros(timer, 1_000).await,
        }
        if request.clears != service::Clears::Before {
            for lane in lanes.iter().flatten() {
                acknowledge(lane.bank.queue);
            }
            write(CLEAR, CAUSES[0] | CAUSES[1] | CAUSES[2]);
        }
        let publish = |lane: &Option<Lane>| {
            if let Some(lane) = lane {
                let at = control(lane.bank.queue) + 12;
                write(at, read(at) | VALID_AND_ENABLE);
            }
        };
        let [to, against] = &lanes;
        // In turns, so that no row is the first publication's.
        if repeat & 1 == 0 {
            publish(to);
            publish(against);
        } else {
            publish(against);
            publish(to);
        }
        let began = timer.now();
        channel(if request.held {
            Channel::Held
        } else {
            Channel::Free
        });
        let mut others = 0_u32;
        let mut first = true;
        loop {
            let span = crate::own_run::micros_between(began, timer.now());
            let raw = read(RAW);
            let mine: u32 = lanes
                .iter()
                .flatten()
                .map(|lane| 1_u32 << lane.bank.queue)
                .fold(0, |mine, bit| mine | bit);
            others |= (read(COMPLETE_STATE) & 0xff | read(QUEUE_STATE) & 0xff) & !mine;
            let was_first = first;
            for lane in lanes.iter_mut().flatten().filter(|lane| !lane.ended) {
                let queue = lane.bank.queue;
                let ends = &mut lane.ends;
                let one = |count: &mut u16| *count = count.saturating_add(1);
                let (completed, collided, timed_out) = events(queue);
                if !(completed || collided || timed_out) && span < BOUND_MICROS {
                    continue;
                }
                let words = vector(queue);
                let primary = read(words + 0x64);
                ends.last = [
                    primary,
                    read(words + 0x4c),
                    read(words + 0x50),
                    read(words + 0x54),
                    read(words + 0x58),
                    read(words + 0x5c),
                    read(words + 0x60),
                ];
                if completed {
                    one(&mut ends.completed);
                    if let Some(count) = ends.statuses.get_mut((primary >> 12 & 7) as usize) {
                        one(count);
                    }
                    if was_first {
                        one(&mut ends.first);
                    }
                    first = false;
                } else if collided {
                    one(&mut ends.collided);
                } else if timed_out {
                    one(&mut ends.timed_out);
                } else {
                    one(&mut ends.silent);
                }
                for (count, cause) in ends.causes.iter_mut().zip(CAUSES) {
                    if raw & cause != 0 {
                        one(count);
                    }
                }
                if ends.micros[0] == 0 || span < ends.micros[0] {
                    ends.micros[0] = span;
                }
                ends.micros[1] = ends.micros[1].max(span);
                ends.total = ends.total.saturating_add(span);
                lane.ended = true;
                if completed {
                    let at = control(queue) + 12;
                    write(at, read(at) & !VALID_AND_ENABLE);
                    acknowledge(queue);
                } else {
                    stop(queue, timer);
                }
            }
            if lanes.iter().flatten().all(|lane| lane.ended) {
                break;
            }
            wait_micros(timer, 20).await;
        }
        channel(Channel::Free);
        for lane in lanes.iter_mut().flatten() {
            lane.ends.others |= others;
        }
        if request.gap_micros != 0 {
            wait_micros(timer, request.gap_micros.into()).await;
        }
    }
    let [to, against] = lanes.map(|lane| lane.map_or_else(BankEnds::default, |lane| lane.ends));
    Replayed::Ran { to, against }
}
