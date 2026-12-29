//! MEASURE, not for main: does WIFI_BB keep a store with CLK_WIFI_APB_EN shut, behind the release of the
//! calibration module's clocks, as the close of RF finds it. The host's ask comes in by `SetPasses`.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use oer_soc_espressif_esp32s31_pac::instances::{modem_syscon, wifi_bb};

/// The upper half of an ask's milliseconds; the lower is which three figures are told.
pub(crate) const ASK: u32 = 0xc80c_0000;
/// CLK_WIFI_APB_EN of MODEM_SYSCON.CLK_CONF1.
const APB: u32 = 1 << 10;

/// The gates as they stood, then eight reads a word: shut, open; the value stored with the gate shut; shut
/// behind it, open behind it; open behind the same store with the gate open; open behind the putting back; and the gates then.
static TOLD: [AtomicU32; 18] = [const { AtomicU32::new(0xdead_beef) }; 18];

pub(crate) fn told(ask: u32) -> [u32; 3] {
    let from = usize::try_from(ask & 0xff).unwrap_or(0) * 3;
    [0, 1, 2].map(|at| TOLD.get(from + at).map_or(0, |word| word.load(Relaxed)))
}

/// Behind `register`: the PHY's module is held, so the modem's bus is open.
pub(crate) fn store() {
    let gates = core::ptr::with_exposed_provenance_mut::<u32>(modem_syscon::BASE + 0x14);
    #[expect(unsafe_code, reason = "MEASURE: words of the modem beside their owner")]
    // SAFETY: aligned words of register blocks, which no reference stands over; the radio's one
    // task runs here, and every word goes back before anything else of it does.
    unsafe {
        let before = gates.read_volatile();
        let shut = before & !APB;
        let open = before | APB;
        TOLD[0].store(before, Relaxed);
        for (at, offset) in [0x30, 0xc80].into_iter().enumerate() {
            let word = core::ptr::with_exposed_provenance_mut::<u32>(wifi_bb::BASE + offset);
            let tell = |index: usize, value: u32| TOLD[1 + at * 8 + index].store(value, Relaxed);
            let through = |gate: u32| {
                gates.write_volatile(gate);
                core::arch::asm!("fence iorw, iorw");
                let _settled = gates.read_volatile();
            };
            through(shut);
            tell(0, word.read_volatile());
            through(open);
            let stood = word.read_volatile();
            tell(1, stood);
            let value = if offset == 0x30 { stood | 1 << 29 } else { 0 };
            tell(2, value);
            through(shut);
            word.write_volatile(value);
            core::arch::asm!("fence iorw, iorw");
            tell(3, word.read_volatile());
            through(open);
            tell(4, word.read_volatile());
            word.write_volatile(value);
            core::arch::asm!("fence iorw, iorw");
            tell(5, word.read_volatile());
            word.write_volatile(if offset == 0x30 { stood } else { u32::MAX });
            core::arch::asm!("fence iorw, iorw");
            tell(6, word.read_volatile());
            tell(7, gates.read_volatile());
        }
        gates.write_volatile(before);
        TOLD[17].store(gates.read_volatile(), Relaxed);
    }
}
