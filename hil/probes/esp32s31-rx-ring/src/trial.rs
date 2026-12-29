//! MEASURE (tasks/762, 762/3, not for a merge): the modem's reset lines pulsed with nothing
//! registered, its clocks open as a registration has them, and the words around them read.

#![expect(
    unsafe_code,
    reason = "a measure: the modem's words by their addresses, no registration alive while one is written"
)]

use oer_hil_services_radio_pair::{
    self as service, Refusal, TRIAL_PAGE, TRIAL_SHARED, TRIAL_WORDS, TrialAsk, TrialLines,
    TrialTable, Tried,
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

/// Words that no registration changed behind a pulse, and four that nothing writes, each with the bits turned over
/// to see whether the pulse takes them back.
const MARKS: [(u16, u32); 14] = [
    (0x3c, 1),
    (0x414, 1),
    (0x420, 1),
    (0x424, 1 << 5),
    (0x428, 1),
    (0x434, 1),
    (0x890, 1 << 12),
    (0x418, 1 << 2),
    (0x88c, 1 << 16),
    (0xc20, 0xf),
    (0x834, 1),
    (0x838, 1),
    (0x83c, 1),
    (0x840, 1),
];
const FRONT_END_AT: usize = 0x2010_0000;

fn front_end() -> FrontEnd {
    service::TRIAL_FRONT_END.map(|offset| read(FRONT_END_AT + usize::from(offset)))
}

type FrontEnd = [u32; service::TRIAL_FRONT_END.len()];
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
    marked: Option<[u32; MARKS.len()]>,
    lines_before: FrontEnd,
    lines_after: FrontEnd,
}

impl TrialBook {
    pub(crate) const NEW: Self = Self {
        pulsed: None,
        up: None,
        before: [0; TRIAL_WORDS.len()],
        behind: [0; ALWAYS],
        after: [0; TRIAL_WORDS.len()],
        marked: None,
        lines_before: [0; service::TRIAL_FRONT_END.len()],
        lines_after: [0; service::TRIAL_FRONT_END.len()],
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
            // With RF open the front end takes a store: the marks set, then taken back.
            TrialAsk::Mark => {
                let at = |offset: u16| FRONT_END_AT + usize::from(offset);
                match self.marked.take() {
                    None => {
                        let stood = MARKS.map(|(offset, _)| read(at(offset)));
                        for ((offset, bits), stood) in MARKS.iter().zip(stood) {
                            write(at(*offset), stood ^ bits);
                        }
                        self.marked = Some(stood);
                    }
                    Some(stood) => {
                        for ((offset, _), stood) in MARKS.iter().zip(stood) {
                            write(at(*offset), stood);
                        }
                    }
                }
                let taken = MARKS.map(|(offset, _)| read(at(offset)));
                let mut values = heapless::Vec::new();
                for word in taken {
                    let _ = values.push(word);
                }
                Tried::Page {
                    page: 0,
                    pages: 1,
                    values,
                }
            }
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
            TrialAsk::Page { .. } | TrialAsk::Mark => Tried::Refused(Refusal::NotUp),
            TrialAsk::ResetConf => reset_conf(timer),
            TrialAsk::Lines { mask } => {
                self.lines_before = front_end();
                let modem = read(SYSCON_RST_CONF);
                write(SYSCON_RST_CONF, modem | (u32::from(mask) << 10 & FRONT_END));
                let first = read(SYSCON_RST_CONF);
                settle(timer);
                write(SYSCON_RST_CONF, modem & !FRONT_END);
                settle(timer);
                let second = read(SYSCON_RST_CONF);
                self.lines_after = front_end();
                Tried::Pulsed { first, second }
            }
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
        let words: &[u32] = match table {
            TrialTable::Before => &self.before,
            TrialTable::Behind => &self.behind,
            TrialTable::After => &self.after,
            TrialTable::LinesBefore => &self.lines_before,
            TrialTable::LinesAfter => &self.lines_after,
            TrialTable::Now | TrialTable::Analog => return Tried::Refused(Refusal::NotUp),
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
