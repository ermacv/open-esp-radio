//! MEASURE, not for main: which gate a load of WIFI_BB_BRX needs, behind the release of the
//! calibration module's clocks. The host's ask comes in by `SetPasses`, whose answer tells the last.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use oer_soc_espressif_esp32s31_pac::instances::{modem_syscon, wifi_bb_brx};

/// The upper half of an ask's milliseconds; the lower is the set of the gates.
pub(crate) const ASK: u32 = 0xc10c_0000;
/// The gates of CLK_CONF1: WifiApb, WifiBb44m, WifiBb.
const GATES: [u32; 3] = [1 << 10, 1 << 2, 0b1_0111_1011];

static ASKED: AtomicU32 = AtomicU32::new(0);
static BEFORE: AtomicU32 = AtomicU32::new(0);
static OPEN: AtomicU32 = AtomicU32::new(0);
static LOADED: AtomicU32 = AtomicU32::new(0);

pub(crate) fn ask(ask: u32) {
    ASKED.store(ask, Relaxed);
}

pub(crate) fn told() -> [u32; 3] {
    [&BEFORE, &OPEN, &LOADED].map(|word| word.load(Relaxed))
}

/// Behind `register`: the PHY's module is held, so the modem's bus is open.
pub(crate) fn load() {
    let ask = ASKED.swap(0, Relaxed);
    if ask & 0xffff_0000 != ASK {
        return;
    }
    let mut open = 0;
    for (at, gates) in GATES.iter().enumerate() {
        if ask >> at & 1 == 1 {
            open |= gates;
        }
    }
    let gates = core::ptr::with_exposed_provenance_mut::<u32>(modem_syscon::BASE + 0x14);
    let block = core::ptr::with_exposed_provenance::<u32>(wifi_bb_brx::BASE + 0x10);
    #[expect(
        unsafe_code,
        reason = "MEASURE: two words of the modem beside their owner"
    )]
    // SAFETY: aligned words of register blocks, which no reference stands over; the radio's one
    // task runs here, and the gates go back before anything else of it does.
    unsafe {
        let before = gates.read_volatile();
        BEFORE.store(before, Relaxed);
        gates.write_volatile(before | open);
        OPEN.store(gates.read_volatile(), Relaxed);
        LOADED.store(block.read_volatile(), Relaxed);
        gates.write_volatile(before);
    }
}
