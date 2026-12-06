//! Each answers wrapper passes every write on to the answers beneath it,
//! so that a device model put under it keeps its state.

use core::cell::Cell;

use oer_tools_test_journal::{Answers, Read, Width, Write};

use super::*;

/// Answers beneath a wrapper that count the writes they are told of: the
/// smallest model with state a wrapper could hide writes from.
#[derive(Default)]
struct Counted(Cell<u32>);

impl Answers for Counted {
    fn written(&self, _: &Write) {
        self.0.set(self.0.get() + 1);
    }

    fn answer(&self, read: &Read<'_>) -> u32 {
        read.written()
    }
}

/// A write of a word of the front-end block.
const WRITE: Write = Write {
    region: regions::fe::REGION,
    offset: 0,
    width: Width::Word,
    value: 0x5a,
    word: 0x5a,
    now: 0,
};

/// Each wrapper, told of three writes, passes each on beneath it.
#[test]
fn each_wrapper_passes_its_writes_on() {
    fn passes<A: Answers>(name: &str, wrapper: A, rest: impl Fn(&A) -> &Counted) {
        for _ in 0..3 {
            wrapper.written(&WRITE);
        }
        assert_eq!(rest(&wrapper).0.get(), 3, "{name}");
    }
    let rest = Counted::default;
    passes(
        "PbusOver",
        PbusOver {
            pbus: PbusAnswers::Idle(HostIdle::AtFirstRead),
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "FrequencyAnswers",
        FrequencyAnswers {
            ready: FrequencyReady::After(0),
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "BbResults",
        BbResults {
            first: 0,
            second: 0,
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "DcFrom",
        DcFrom {
            from: 0,
            dc: [0; 3],
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "ActiveFrom",
        ActiveFrom {
            from: 0,
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "DcByLevel",
        DcByLevel {
            raised: [0; 3],
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "DcByCodes",
        DcByCodes {
            first: [0; 2],
            second: [0; 2],
            scale: 1,
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "EstimatorAnswers",
        EstimatorAnswers {
            ready: EstimatorReady::Never,
            active: 0,
            dc: [0; 3],
            signal: SignalWords::Constant([0; 4]),
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "SarAnswers",
        SarAnswers {
            ready: ReadyAfter::Never,
            sample: (|_| 0) as fn(u32) -> u16,
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "TxDcAnswers",
        TxDcAnswers {
            ready: ReadyAfter::Never,
            comparators: (|_| [false; 2]) as fn(u32) -> [bool; 2],
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "BasebandFirstResult",
        BasebandFirstResult {
            first: 0,
            rest: rest(),
        },
        |w| &w.rest,
    );
    passes(
        "DcoSamples",
        DcoSamples {
            sample: |_: [u16; 2]| 0_u16,
            rest: rest(),
        },
        |w| &w.rest,
    );
}
