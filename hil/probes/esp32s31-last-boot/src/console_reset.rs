//! The console's block reset under the running program, and what it leaves. A try, on a branch.
#![expect(
    unsafe_code,
    reason = "the probe's second reach of the console's words"
)]

use core::cell::{Cell, RefCell};

use oer_hil_services_last_boot::{BLOCK_WORDS, MOMENTS, Times, Variant, Words};
use oer_portable_machine_mmio::Instance;
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_esp32s31_composition::start::Timer;
use oer_soc_espressif_esp32s31_pac::instances;

const BLOCK: usize = <instances::UsbDevice as Instance>::BASE;
const BUS_CLOCK: usize = <instances::HpSysClkrst as Instance>::BASE + 0x144;
const PHY_CLOCK_RESET: usize = <instances::CnntSys as Instance>::BASE + 0x34;

const INT_RAW: usize = BLOCK + 0x08;
const INT_ENA: usize = BLOCK + 0x10;
const CONF0: usize = BLOCK + 0x18;
const FRAME: usize = BLOCK + 0x24;
const BUS_RESET_ST: usize = BLOCK + 0x68;

const RESET: u32 = 1 << 31;
/// The driver's three events: a packet received, the FIFO empty, the bus reset.
const EVENTS: u32 = 1 << 2 | 1 << 3 | 1 << 9;
const PULL_OVERRIDE: u32 = 1 << 8;
const PULL_UPS: u32 = 1 << 9 | 1 << 11;
const PAD: u32 = 1 << 14;
const SOF: u32 = 1 << 1;

/// The host's own way back is waited for so long, and after the program's as long again.
const PATIENCE: Duration = Duration::from_secs(10);
/// The leave of the program's own way back.
const OWN_LEAVE: u32 = 10_000;

fn read(at: usize) -> u32 {
    // SAFETY: `at` is a word of a block that is clocked, and its read has no effect.
    unsafe { (at as *const u32).read_volatile() }
}

fn write(at: usize, value: u32) {
    // SAFETY: as `read`; the driver writes none of these words after it was made, but the
    // enables, which it wrote once.
    unsafe { (at as *mut u32).write_volatile(value) }
}

fn words() -> Words {
    Words {
        taken: true,
        block: core::array::from_fn::<u32, BLOCK_WORDS, _>(|word| read(BLOCK + 4 + 4 * word)),
        clocks: [read(BUS_CLOCK), read(PHY_CLOCK_RESET)],
    }
}

/// What the two futures of the program share.
pub struct Seen {
    words: RefCell<[Words; MOMENTS.len()]>,
    times: Cell<Times>,
    from: Cell<Option<Instant>>,
}

impl Seen {
    /// The words as this start received them, before the driver is made.
    pub fn received() -> Self {
        let mut kept = [Words::NONE; MOMENTS.len()];
        kept[0] = words();
        Self {
            words: RefCell::new(kept),
            times: Cell::new(Times::default()),
            from: Cell::new(None),
        }
    }

    pub fn words(&self, moment: u8) -> Words {
        self.words
            .borrow()
            .get(usize::from(moment))
            .copied()
            .unwrap_or(Words::NONE)
    }

    /// The host asks: it is there.
    pub fn asked(&self, now: Instant) -> Times {
        let mut times = self.times.get();
        times.asked = times.asked.or(self.since(now));
        self.times.set(times);
        times
    }

    fn since(&self, now: Instant) -> Option<u32> {
        let from = self.from.get()?;
        u32::try_from(now.saturating_duration_since(from).as_micros()).ok()
    }

    fn keep(&self, moment: usize, words: Words) {
        self.words.borrow_mut()[moment] = words;
    }

    fn told(&self, tell: impl FnOnce(&mut Times)) {
        let mut times = self.times.get();
        tell(&mut times);
        self.times.set(times);
    }
}

fn spin(timer: &Timer<'_>, micros: u32) {
    let until = timer
        .now()
        .saturating_add(Duration::from_micros(micros.into()));
    while timer.now() < until {}
}

fn leave(timer: &Timer<'_>, micros: u32) {
    write(CONF0, (read(CONF0) | PULL_OVERRIDE) & !(PULL_UPS | PAD));
    spin(timer, micros);
}

/// Set and clear the block's reset, as the vendor's pulse: what the words are in it, and right
/// after it.
fn pulse() -> [Words; 2] {
    let word = read(PHY_CLOCK_RESET);
    write(PHY_CLOCK_RESET, word | RESET);
    let held = words();
    write(PHY_CLOCK_RESET, word & !RESET);
    [held, words()]
}

/// Do `variant`, the interrupts masked; then the driver's enables again.
fn made(timer: &Timer<'_>, variant: Variant) -> Option<[Words; 2]> {
    let seen = oer_portable_machine_riscv::interrupt_free(|| match variant {
        Variant::Nothing => None,
        Variant::Pulse => Some(pulse()),
        Variant::LeaveAndPulse { micros } => {
            leave(timer, micros);
            Some(pulse())
        }
        Variant::LeaveAndReturn { micros } => {
            let pads = read(CONF0);
            leave(timer, micros);
            write(CONF0, pads);
            None
        }
    });
    if !matches!(variant, Variant::Nothing) {
        write(INT_ENA, read(INT_ENA) | EVENTS);
    }
    seen
}

/// Try `variant`. True once the host asked what came of it; false where neither it nor the
/// program's own way back brought the host.
pub async fn tried(seen: &Seen, timer: &Timer<'_>, variant: Variant) -> bool {
    seen.keep(1, words());
    for moment in 2..MOMENTS.len() {
        seen.keep(moment, Words::NONE);
    }
    seen.times.set(Times::default());
    if let Some([held, released]) = made(timer, variant) {
        seen.keep(2, held);
        seen.keep(3, released);
    }
    let from = timer.now();
    seen.from.set(Some(from));
    let frame = read(FRAME);
    let moments = [1_000, 10_000, 100_000, 1_000_000];
    let mut next = 0;
    // Dense for a second, each turn given to the console's own task.
    loop {
        let now = timer.now();
        let Some(since) = seen.since(now) else { break };
        let bus = read(BUS_RESET_ST) & 1;
        seen.told(|times| {
            if times.frame.is_none() && (read(FRAME) != frame || read(INT_RAW) & SOF != 0) {
                times.frame = Some(since);
            }
            if times.bus_in_reset.is_none() && bus == 0 {
                times.bus_in_reset = Some(since);
            }
            if times.bus_in_reset.is_some() && times.bus_stands.is_none() && bus == 1 {
                times.bus_stands = Some(since);
            }
        });
        if let Some(at) = moments.get(next)
            && since >= *at
        {
            seen.keep(4 + next, words());
            next += 1;
        }
        if next == moments.len() {
            break;
        }
        timer
            .wait_until(now.saturating_add(Duration::from_micros(20)))
            .await;
    }
    if came(seen, timer, from.saturating_add(PATIENCE)).await {
        return true;
    }
    let _ = made(timer, Variant::LeaveAndPulse { micros: OWN_LEAVE });
    let since = seen.since(timer.now());
    seen.told(|times| times.own_way_back = since);
    came(seen, timer, timer.now().saturating_add(PATIENCE)).await
}

/// Whether the host asks by `until`.
async fn came(seen: &Seen, timer: &Timer<'_>, until: Instant) -> bool {
    loop {
        if seen.times.get().asked.is_some() {
            return true;
        }
        let now = timer.now();
        if now >= until {
            return false;
        }
        timer
            .wait_until(now.saturating_add(Duration::from_millis(20)))
            .await;
    }
}
