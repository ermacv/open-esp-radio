use std::vec::Vec;

use oer_protocols_host_link_line::Bare;

use super::*;

const OBSERVED: Observed = Observed {
    stop_confirmed: true,
    mtvec: 0x4000_0003,
    mtvt: 0x4000_0400,
    pending: [1, 0, 1 << 7, 0, 0, 1 << 31],
};

#[test]
fn a_report_names_its_trap_with_the_vector_registers_and_then_the_pending_sources() {
    let mut said = Vec::new();
    report(7, 0x5013_1378, &OBSERVED, |line| {
        said.push(Bare::new(line.values()).unwrap().to_string());
        Ok(())
    })
    .unwrap();
    assert_eq!(
        said,
        [
            "7 0x50131378 0x40000003 0x40000400",
            "0x1 0x0 0x80 0x0 0x0 0x80000000"
        ]
    );
}

#[test]
fn a_refused_line_ends_the_report() {
    for refused in 0..2 {
        let mut count = 0;
        let report = report(7, 0, &OBSERVED, |_| {
            let accept = count != refused;
            count += 1;
            if accept { Ok(()) } else { Err(Refused) }
        });
        assert_eq!((report, count), (Err(Refused), refused + 1));
    }
}
