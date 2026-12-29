//! MEASURE (tasks/762, 762/3, not for a merge): the modem's reset lines pulsed with nothing
//! registered, its clocks open as a registration has them, and the words around them read.

#![expect(
    unsafe_code,
    reason = "a measure: the modem's words by their addresses, no registration alive while one is written"
)]

use core::cell::Cell;

use oer_portable_time_contracts_settle::{Ask, SettleCounter, SettleLimit};
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;

use oer_hil_services_radio_pair::{
    self as service, Refusal, TRIAL_PAGE, TRIAL_SHARED, TRIAL_WORDS, TrialAsk, TrialFailure,
    TrialLines, TrialTable, Tried,
};

use crate::phy::{Phy, SessionTimer};
use oer_soc_espressif_esp32s31_drivers_radio_phy::Rf;
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::short_settle;

const MODEM_CTRL0: usize = 0x2058_7040;
const MODEM_CONF: usize = 0x2058_71e0;
const SYSCON_CLK_CONF: usize = 0x2010_9c04;
const SYSCON_RST_CONF: usize = 0x2010_9c10;
const SYSCON_CLK_CONF1: usize = 0x2010_9c14;
const SYSCON_WIFI_BB_CFG: usize = 0x2010_9c18;
const LPCON_CLK_CONF: usize = 0x2010_f018;
/// Bit 2, `CLK_I2C_MST_FO`: the loader leaves it set, and it holds the clock on over the gate.
const LPCON_FORCE_ON: usize = 0x2010_f01c;
const LPCON_RST_CONF: usize = 0x2010_f024;
const ANA_CONF1: usize = 0x2010_f81c;
const MARK: u32 = 0x123;
/// `MODEM_CONF.MODEM_RST_EN`; the two source gates, `MODEM_PLL_CLK_EN` and `MODEM_XTAL_CLK_EN`.
const MODEM_RST_EN: u32 = 1 << 1;
const SOURCE_GATES: u32 = 0b11 << 4;
/// `MODEM_RST_CONF`'s five lines of the front end, bits 14:10; `RST_CONF.RST_I2C_MST`.
const FRONT_END: u32 = 0b1_1111 << 10;
const I2C_MASTER: u32 = 1 << 2;
/// `MODEM_SYSCON` and `MODEM_LPCON`, the first words of the table: readable with their gates closed.
const ALWAYS: usize = 13 + 23;

fn read(address: usize) -> u32 {
    // SAFETY: a measure: one volatile read of a word of the modem, its clocks open.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write(address: usize, value: u32) {
    // SAFETY: a measure: one volatile store of a clock or a reset word, no registration alive and no
    // other task on the word.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

/// What makes a registration's poll run out, and how many polls it began.
pub(crate) struct Breaker {
    cycles: CycleCounter,
    begun: Cell<u32>,
    armed: Cell<Option<(TrialFailure, u32)>>,
    /// `CLK_CONF_FORCE_ON` as it stood before the gate was closed, until the registration has ended.
    forced: Cell<Option<u32>>,
}

impl Breaker {
    pub(crate) const fn new(cycles: CycleCounter) -> Self {
        Self {
            cycles,
            begun: Cell::new(0),
            armed: Cell::new(None),
            forced: Cell::new(None),
        }
    }

    pub(crate) fn arm(&self, how: TrialFailure, at: u32) {
        let skips = &oer_soc_espressif_esp32s31_drivers_radio_phy::TRIAL_SKIPS;
        match how {
            TrialFailure::Skip => skips.store(true, core::sync::atomic::Ordering::SeqCst),
            TrialFailure::Write => skips.store(false, core::sync::atomic::Ordering::SeqCst),
            TrialFailure::Start(duty) => oer_soc_espressif_esp32s31_drivers_radio_phy::TRIAL_START
                .store(duty.into(), core::sync::atomic::Ordering::SeqCst),
            TrialFailure::Time | TrialFailure::TimeHeld | TrialFailure::Gate => {}
        }
        self.begun.set(0);
        self.armed.set(Some((how, at)));
    }

    /// The polls begun since it was armed.
    pub(crate) fn disarm(&self) -> u32 {
        self.armed.set(None);
        if let Some(word) = self.forced.take() {
            write(LPCON_FORCE_ON, word);
        }
        self.begun.get()
    }

    /// A poll ran out: the ones behind it have their time again.
    pub(crate) fn ran_out(&self) {
        if let Some((TrialFailure::TimeHeld, _)) = self.armed.take() {
            short_settle(&self.cycles, SettleLimit::constant::<20>());
        }
    }

    /// Whether the poll that begins has no time.
    fn begins(&self) -> bool {
        let this = self.begun.get();
        self.begun.set(this.saturating_add(1));
        match self.armed.get() {
            Some((TrialFailure::Time | TrialFailure::TimeHeld, at)) => this >= at,
            Some((TrialFailure::Gate, at)) if this >= at => {
                let forced = read(LPCON_FORCE_ON);
                self.forced.set(Some(forced));
                write(LPCON_FORCE_ON, forced & !I2C_MASTER);
                write(LPCON_CLK_CONF, read(LPCON_CLK_CONF) & !I2C_MASTER);
                self.armed.set(None);
                false
            }
            Some(_) | None => false,
        }
    }
}

/// The session's settle counter: the hart's cycles, with a poll's limit as the breaker says.
impl SettleCounter for Breaker {
    type Counter = <CycleCounter as SettleCounter>::Counter;
    fn begin(&self, ask: Ask) -> Ticks<Self::Counter> {
        if matches!(ask, Ask::Poll(_)) && self.begins() {
            return Ticks::ZERO;
        }
        self.cycles.begin(ask)
    }
    fn cycles(&self, limit: SettleLimit) -> Ticks<Self::Counter> {
        self.cycles.cycles(limit)
    }
    fn sample(&self) -> Reading<Self::Counter> {
        self.cycles.sample()
    }
}

/// The modem's clock words.
#[derive(Clone, Copy)]
struct Clocks {
    bus: u32,
    conf: u32,
    syscon: u32,
    syscon1: u32,
    lpcon: u32,
    /// `WIFI_BB_CFG`: no clock, but the baseband's words are not read with the value of the closed RF.
    baseband: u32,
}

impl Clocks {
    fn read() -> Self {
        Self {
            bus: read(MODEM_CTRL0),
            conf: read(MODEM_CONF),
            syscon: read(SYSCON_CLK_CONF),
            syscon1: read(SYSCON_CLK_CONF1),
            lpcon: read(LPCON_CLK_CONF),
            baseband: read(SYSCON_WIFI_BB_CFG),
        }
    }

    /// The source moved as the vendor moves it: both gates off, then the select and its one gate.
    fn source(conf: u32) {
        let now = read(MODEM_CONF);
        if now & !MODEM_RST_EN != conf & !MODEM_RST_EN {
            write(MODEM_CONF, now & !SOURCE_GATES);
            write(MODEM_CONF, conf & !MODEM_RST_EN);
        }
    }

    fn gates(self) {
        write(SYSCON_CLK_CONF, self.syscon);
        write(SYSCON_CLK_CONF1, self.syscon1);
        write(LPCON_CLK_CONF, self.lpcon);
    }
}

type Table = [u32; TRIAL_WORDS.len()];

pub(crate) struct TrialBook {
    /// When the last pulse was, until the host asks again.
    pub(crate) pulsed: Option<oer_portable_time_values::Instant>,
    /// The clocks as the last registration had them, from a page read with RF open.
    up: Option<Clocks>,
    before: Table,
    /// `MODEM_SYSCON` and `MODEM_LPCON` right behind a pulse, their gates not written again.
    behind: [u32; ALWAYS],
    after: Table,
}

impl TrialBook {
    pub(crate) const NEW: Self = Self {
        pulsed: None,
        up: None,
        before: [0; TRIAL_WORDS.len()],
        behind: [0; ALWAYS],
        after: [0; TRIAL_WORDS.len()],
    };

    /// With RF open.
    pub(crate) fn up(
        &mut self,
        ask: TrialAsk,
        phy: &mut Phy<'_, '_, '_>,
        timer: &SessionTimer<'_>,
    ) -> Tried {
        match ask {
            TrialAsk::Page { table, page } => match table {
                TrialTable::Now => {
                    self.up = Some(Clocks::read());
                    paged(page, TRIAL_WORDS.len(), |at| {
                        TRIAL_WORDS
                            .get(at)
                            .map_or(0, |address| read(*address as usize))
                    })
                }
                TrialTable::Analog => {
                    let Rf::Open(mut open) = phy.rf() else {
                        return Tried::Refused(Refusal::NotUp);
                    };
                    paged(page, service::TRIAL_ANALOG.len(), |at| {
                        service::TRIAL_ANALOG
                            .get(at)
                            .and_then(|(block, index)| open.trial_read_analog(*block, *index))
                            .map_or(u32::MAX, u32::from)
                    })
                }
                _ => self.kept(table, page),
            },
            TrialAsk::Pulse(TrialLines::Modem) => {
                let conf = read(MODEM_CONF);
                write(MODEM_CONF, conf | MODEM_RST_EN);
                let held = read(MODEM_CONF);
                settle(timer);
                write(MODEM_CONF, conf & !MODEM_RST_EN);
                Tried::Pulsed {
                    first: held,
                    second: read(MODEM_CONF),
                }
            }
            _ => Tried::Refused(Refusal::AlreadyUp),
        }
    }

    /// With nothing registered.
    pub(crate) fn at_rest(&mut self, ask: TrialAsk, timer: &SessionTimer<'_>) -> Tried {
        if let TrialAsk::Page { table, page } = ask {
            return self.kept(table, page);
        }
        let Some(up) = self.up else {
            return Tried::Refused(Refusal::NotUp);
        };
        // The bus first: with it closed the modem's own words are not read.
        let bus = read(MODEM_CTRL0);
        write(MODEM_CTRL0, up.bus);
        let rest = Clocks::read();
        Clocks::source(up.conf);
        up.gates();
        settle(timer);
        let answer = match ask {
            TrialAsk::Page { .. } | TrialAsk::Fail { .. } => Tried::Refused(Refusal::NotUp),
            TrialAsk::ResetConf => reset_conf(timer),
            TrialAsk::Look { into, group } => {
                let baseband = matches!(group, service::TrialGroup::Baseband);
                if baseband {
                    write(SYSCON_WIFI_BB_CFG, up.baseband);
                    settle(timer);
                }
                let into = match into {
                    TrialTable::After => &mut self.after,
                    _ => &mut self.before,
                };
                for (word, address) in into.iter_mut().zip(&TRIAL_WORDS) {
                    if group.has(*address) {
                        *word = read(*address as usize);
                    }
                }
                if baseband {
                    write(SYSCON_WIFI_BB_CFG, rest.baseband);
                }
                Tried::Looked
            }
            TrialAsk::Pulse(lines) => {
                let (first, second) = pulsed(lines, timer);
                settle(timer);
                for (word, address) in self.behind.iter_mut().zip(&TRIAL_SHARED) {
                    *word = read(*address as usize);
                }
                Tried::Pulsed { first, second }
            }
        };
        rest.gates();
        Clocks::source(rest.conf);
        write(MODEM_CTRL0, bus);
        answer
    }

    fn kept(&self, table: TrialTable, page: u16) -> Tried {
        if matches!(table, TrialTable::Duty) {
            let duty = &oer_soc_espressif_esp32s31_drivers_radio_phy::TRIAL_DUTY;
            return paged(page, duty.len(), |at| {
                duty.get(at)
                    .map_or(0, |word| word.load(core::sync::atomic::Ordering::SeqCst))
            });
        }
        let words: &[u32] = match table {
            TrialTable::Before => &self.before,
            TrialTable::Behind => &self.behind,
            TrialTable::After => &self.after,
            TrialTable::Now | TrialTable::Analog | TrialTable::Duty => {
                return Tried::Refused(Refusal::NotUp);
            }
        };
        paged(page, words.len(), |at| words.get(at).copied().unwrap_or(0))
    }
}

fn reset_conf(timer: &SessionTimer<'_>) -> Tried {
    let mut told = [[0; 3]; 4];
    for (line, told) in told.iter_mut().enumerate() {
        let idle = read(LPCON_RST_CONF);
        write(LPCON_RST_CONF, idle | 1 << line);
        let held = read(LPCON_RST_CONF);
        settle(timer);
        write(LPCON_RST_CONF, idle & !(1 << line));
        *told = [idle, held, read(LPCON_RST_CONF)];
    }
    settle(timer);
    write(ANA_CONF1, MARK);
    let before = read(ANA_CONF1);
    write(LPCON_RST_CONF, I2C_MASTER);
    settle(timer);
    let held = read(ANA_CONF1);
    write(ANA_CONF1, MARK);
    let written = read(ANA_CONF1);
    write(LPCON_RST_CONF, 0);
    settle(timer);
    let gone = read(ANA_CONF1);
    write(ANA_CONF1, MARK);
    Tried::ResetConf(told, [before, held, written, gone, read(ANA_CONF1)])
}

fn pulsed(lines: TrialLines, timer: &SessionTimer<'_>) -> (u32, u32) {
    match lines {
        TrialLines::Modem => {
            let conf = read(MODEM_CONF);
            write(MODEM_CONF, conf | MODEM_RST_EN);
            for _ in 0..200 {
                settle(timer);
            }
            let held = read(ANA_CONF1);
            write(ANA_CONF1, MARK);
            let written = read(ANA_CONF1);
            write(MODEM_CONF, conf & !MODEM_RST_EN);
            (held, written)
        }
        TrialLines::FrontEndAndMaster => {
            let modem = read(SYSCON_RST_CONF);
            write(SYSCON_RST_CONF, modem | FRONT_END);
            let first = read(SYSCON_RST_CONF);
            settle(timer);
            write(SYSCON_RST_CONF, modem & !FRONT_END);
            let low = read(LPCON_RST_CONF);
            write(LPCON_RST_CONF, low | I2C_MASTER);
            let second = read(LPCON_RST_CONF);
            settle(timer);
            write(LPCON_RST_CONF, low & !I2C_MASTER);
            (first, second)
        }
    }
}

/// A line held, and what it resets left to come back: 5 us.
const SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<5>();

fn settle(timer: &SessionTimer<'_>) {
    short_settle(timer, SETTLE);
}

fn paged(page: u16, length: usize, mut value: impl FnMut(usize) -> u32) -> Tried {
    let pages = length.saturating_add(TRIAL_PAGE - 1) / TRIAL_PAGE;
    let first = usize::from(page).saturating_mul(TRIAL_PAGE);
    if usize::from(page) >= pages {
        return Tried::Refused(Refusal::NoSuchPage);
    }
    let mut values = heapless::Vec::new();
    for at in first..length.min(first.saturating_add(TRIAL_PAGE)) {
        let _ = values.push(value(at));
    }
    Tried::Page {
        page,
        pages: pages as u16,
        values,
    }
}
