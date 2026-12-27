//! MEASURE (768): words that the host names, and the baseband's CCA counter.
use super::{Timer, service, wait_micros};
use service::{CcaCounted, CcaWindow, Of, Words, WordsAre};

fn at(of: Of, offset: u16) -> Option<usize> {
    let (base, octets) = match of {
        Of::Mac => (0x2010_4000, 0x2000),
        Of::Bb => (0x2010_7000, 0x1000),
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

const CONTROL: usize = 0x2010_7c58;
const RESULTS: [usize; 2] = [0x2010_7c5c, 0x2010_7c60];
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
