//! The application's start on the ESP32-S31, and the one module that names the chip.

use core::convert::Infallible;

use oer::esp32s31::host_link::{Image, Mount, SaysWell, boot_identity, serve};
use oer::esp32s31::{
    Chip, Entropy, First, InterruptTable, Interrupts, Root, StartFault, Time, Waits, console,
};
use oer::host_link::{LanePlace, Lanes, Level, Logs, NoRequests, Writer, image_keys, log, text};
use oer::time::{Clock as _, Duration, Timer as _};
use oer_portable_memory_placement::{Next, Place, pinned};

/// The link's state: only its task touches it.
static WRITER: Place<First, Writer> = Place::new(Writer::new());
/// The lane of the application's task: the lines that it said and the link has not.
static LANE: Place<Next<First>, LanePlace<16>> =
    Place::new(LanePlace::new(Logs::FromTheStart(Level::Info)));

/// MEASURE: what is counted of the words.
static TALLY: Place<Next<Next<First>>, Tally> = Place::new(Tally {
    octets: [[[0; 256]; 4]; 4],
    first: [0; 8192],
    repeats: 0,
});
static TABLE: Place<Next<Next<Next<First>>>, Table> = Place::new(Table::EMPTY);

struct Tally {
    octets: [[[u32; 256]; 4]; 4],
    first: [u32; 8192],
    repeats: u32,
}

const ROUNDS: usize = 40_000;

struct Table {
    ones: [[u32; 32]; 4],
    last: [u32; 4],
    same: [u32; 4],
    differ: [u32; 4],
}

impl Tally {
    fn clear(&mut self) {
        for octets in self.octets.iter_mut().flatten() {
            octets.fill(0);
        }
        self.first.fill(0);
        self.repeats = 0;
    }
    /// A word among those of the first 4096 rounds.
    fn keeps(&mut self, word: u32) {
        for step in 0..8192_u32 {
            let at = word
                .wrapping_mul(0x9e37_79b1)
                .wrapping_shr(19)
                .wrapping_add(step)
                & 8191;
            match self.first.get_mut(at as usize) {
                Some(place) if *place == 0 => {
                    *place = word;
                    return;
                }
                Some(place) if *place == word => {
                    self.repeats = self.repeats.wrapping_add(1);
                    return;
                }
                _ => {}
            }
        }
    }
    /// Ten times the chi square of each octet of the words at `place`.
    fn chi(&self, place: usize) -> [u32; 4] {
        let mut chi = [0; 4];
        if let Some(tables) = self.octets.get(place) {
            for (chi, table) in chi.iter_mut().zip(tables) {
                let squares: u64 = table.iter().map(|&n| u64::from(n) * u64::from(n)).sum();
                let all = ROUNDS as u64;
                *chi = (squares * 2560 / all - all * 10) as u32;
            }
        }
        chi
    }
}

impl Table {
    const EMPTY: Self = Self {
        ones: [[0; 32]; 4],
        last: [0; 4],
        same: [0; 4],
        differ: [0; 4],
    };
    fn clear(&mut self) {
        for ones in &mut self.ones {
            ones.fill(0);
        }
        self.last.fill(0);
        self.same.fill(0);
        self.differ.fill(0);
    }
    fn takes(&mut self, round: usize, words: [u32; 4], tally: &mut Tally) {
        if round < 4096 {
            tally.keeps(words.first().copied().unwrap_or(0));
        }
        let rows = self.ones.iter_mut().zip(&mut self.last);
        let rows = rows.zip(self.same.iter_mut().zip(&mut self.differ));
        let rows = rows.zip(tally.octets.iter_mut().zip(words));
        for (((ones, last), (same, differs)), (octets, word)) in rows {
            for (bit, ones) in (0_u32..).zip(ones) {
                *ones = ones.wrapping_add(word.wrapping_shr(bit) & 1);
            }
            for (table, octet) in octets.iter_mut().zip(word.to_le_bytes()) {
                if let Some(count) = table.get_mut(usize::from(octet)) {
                    *count = count.wrapping_add(1);
                }
            }
            let differ = (word ^ *last).count_ones();
            *same = same.wrapping_add(u32::from(differ == 0));
            *differs = differs.wrapping_add(differ);
            *last = word;
        }
    }
    /// The farthest that a bit's ones are from a half, the words equal to the last, a hundred times the bits that differ.
    fn told(&self, place: usize) -> [u32; 3] {
        let half = ROUNDS as u32 / 2;
        let skew = self
            .ones
            .get(place)
            .and_then(|ones| ones.iter().map(|ones| ones.abs_diff(half)).max());
        let (same, differ) = (self.same.get(place), self.differ.get(place));
        let differ = differ.map_or(0, |&all| u64::from(all).wrapping_mul(100) / ROUNDS as u64);
        [skew.unwrap_or(0), same.copied().unwrap_or(0), differ as u32]
    }
}

image_keys! {
    /// What the link answers by itself: the program serves nothing of its own.
    KEYS = []
}

const IMAGE: Image = Image {
    keys: KEYS,
    well: SaysWell::Program,
};

oer::esp32s31::entry!(main);

fn main(chip: Chip) -> ! {
    let Err(fault) = start(chip);
    fault.record_and_reset()
}

fn start(chip: Chip) -> Result<Infallible, StartFault> {
    let (chip, irq, hart) = chip.adopt(InterruptTable)?;
    let Interrupts {
        alarm,
        console_usb,
        wake,
    } = irq;
    let time = Time::start(chip.system_timer)?;
    let waits = Waits::new();
    let own = hart.waits(&waits, time.clock, alarm, time.alarm1);
    let mut entropy = Entropy::new(chip.entropy, chip.cycles);
    let boot = boot_identity(&mut entropy)?;
    let (writer, rights) = chip.rights.next();
    let (lane, rights) = rights.next();
    let (tally, rights) = rights.next();
    let (table, _rights) = rights.next();
    let table = TABLE.take(table);
    let tally = TALLY.take(tally);
    let (mut lane, said) = LANE.take(lane).split(text!("work"), time.clock);
    let mut lanes = Lanes::new([said]);
    let (_clocks, shares) = chip.clocks.running();
    let mut console = console::device(&hart, chip.console, console_usb, shares.console);
    let on_hart = hart.on_hart();
    let well = hart.well();
    let console_timer = own.timer();
    pinned!(
        link = async {
            let mut console = console.on(&on_hart, &console_timer).await;
            let mount = Mount {
                writer: WRITER.take(writer),
                observer: &mut (),
                commander: &mut (),
                lanes: &mut lanes,
            };
            match serve::<NoRequests, _, _>(console.stream(), boot, IMAGE, mount).await {}
        }
    );
    let timer = own.timer();
    pinned!(
        work = async {
            let since = timer.now();
            well.said();
            // MEASURE (tasks/761): the generator of random numbers left alone.
            macro_rules! sleep {
                ($of:expr) => {
                    if let Some(next) = timer.now().checked_add($of) {
                        timer.wait_until(next).await;
                    }
                };
            }
            macro_rules! life {
                ($repetition:expr, $adaptive:expr, $most:expr) => {{
                    entropy.again($repetition, $adaptive);
                    let from = timer.now();
                    let (ran, code) = loop {
                        let [flag, code] = entropy.look();
                        let ran = timer.now().checked_duration_since(from);
                        let ran = ran.map_or(0, |ran| ran.as_micros() as u32);
                        if flag != 0 {
                            break (ran, code);
                        }
                        if ran > $most {
                            break (u32::MAX, code);
                        }
                        if ran > 1000 {
                            sleep!(Duration::from_millis(1));
                        }
                    };
                    log!(
                        lane,
                        Info,
                        "L {} {} {} {}",
                        $repetition,
                        $adaptive,
                        ran,
                        code
                    );
                    sleep!(Duration::from_millis(20));
                }};
            }
            sleep!(Duration::from_secs(1));
            // F: fresh words against those of a generator that runs on.
            for bare in [0_u32, 1] {
                for (kind, wait) in [(0_u32, 1_u32), (1, 40), (2, 87), (3, 100), (3, 100)] {
                    entropy.again(0x1f, 0x12);
                    if bare != 0 {
                        entropy.bare();
                    }
                    sleep!(Duration::from_millis(5));
                    table.clear();
                    for round in 0..ROUNDS {
                        if kind != 3 {
                            entropy.again(0x1f, 0x12);
                            if bare != 0 {
                                entropy.bare();
                            }
                        }
                        entropy.pause(wait);
                        table.takes(round, entropy.four(), tally);
                        if round % 64 == 63 {
                            sleep!(Duration::from_micros(200));
                        }
                    }
                    let repeats = tally.repeats;
                    log!(lane, Info, "F {} {} {} {}", bare, kind, wait, repeats);
                    for place in 0..4_usize {
                        let [skew, same, differ] = table.told(place);
                        log!(
                            lane,
                            Info,
                            "G {} {} {} {} {}",
                            bare,
                            kind,
                            skew,
                            same,
                            differ
                        );
                        let [a, b, c, d] = tally.chi(place);
                        log!(lane, Info, "X {} {} {} {} {}", bare, kind, a, b, c);
                        log!(lane, Info, "Y {}", d);
                        sleep!(Duration::from_millis(50));
                    }
                    tally.clear();
                }
            }
            for _ in 0..25 {
                for adaptive in [10_u32, 11, 12, 13, 14, 15] {
                    life!(511_u32, adaptive, 3_000_000_u32);
                }
                for repetition in [2_u32, 3, 4, 5, 6, 7, 8, 9] {
                    life!(repetition, 511_u32, 2_000_000_u32);
                }
            }
            for _ in 0..25 {
                life!(511_u32, 16_u32, 20_000_000_u32);
                life!(511_u32, 17_u32, 60_000_000_u32);
            }
            loop {
                for idle in [60_u32, 10, 10, 10, 10, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1] {
                    entropy.again(0x1f, 0x12);
                    sleep!(Duration::from_secs(idle));
                    let [flag, code] = entropy.look();
                    log!(lane, Info, "S {} {} {}", idle, flag, code);
                }
                for _ in 0..2 {
                    life!(0x1f_u32, 0x12_u32, 60_000_000_u32);
                }
                let ran = timer.now().checked_duration_since(since);
                if ran.map_or(0, Duration::whole_secs) > 1500 {
                    log!(lane, Info, "OER-RESULT: pass it ran");
                    sleep!(Duration::from_secs(5));
                }
            }
        }
    );
    let lines = chip.software_interrupts;
    hart.run(
        own,
        chip.watchdogs.rtc,
        lines.line0,
        wake,
        lines.irq0,
        (Root::new(link), Root::new(work)),
    )
}
