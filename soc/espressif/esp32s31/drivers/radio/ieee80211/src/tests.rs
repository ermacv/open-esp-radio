use std::vec::Vec;

use oer_ip_espressif_wifi_mac_receive_order::RebindBlocked;

use super::*;

/// Each service is counted by what it sent down and by why it left a unit.
#[test]
fn a_run_s_record_counts_each_service() {
    let served = |rebound, joined, longer, stop| Served {
        rebound,
        joined,
        longer,
        stop,
    };
    let mut record = RingRecord::default();
    for service in [
        served(2, 0, 0, Stop::NoSpare),
        served(0, 1, 0, Stop::NoPlace),
        served(0, 0, 0, Stop::DownFull),
        served(1, 0, 2, Stop::Blocked(RebindBlocked::AtNext)),
        served(4, 0, 0, Stop::Walked),
    ] {
        record.count(&service);
    }
    let expected = RingRecord {
        entries: 0,
        rebound: 7,
        joined: 1,
        longer: 2,
        no_spare: 1,
        no_place: 1,
        down_full: 1,
        blocked: 1,
    };
    assert_eq!(record, expected);
}

/// What the guard did to the enable word, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wrote {
    Published,
    Masked,
}

#[derive(Default)]
struct Enable(Vec<Wrote>);

impl BankEnable for Enable {
    type Mask = ();
    fn publish(&mut self, (): ()) {
        self.0.push(Wrote::Published);
    }
    fn mask_all(&mut self) {
        self.0.push(Wrote::Masked);
    }
}

#[test]
fn the_bank_is_masked_at_its_take_unmasked_by_its_publication_and_masked_by_each_end() {
    let mut enable = Enable::default();
    {
        let masked = Masked::take(&mut enable);
        let unmasked = masked.publish(());
        let masked = unmasked.mask();
        let _unmasked = masked.publish(());
    }
    assert_eq!(
        enable.0,
        [
            Wrote::Masked,
            Wrote::Published,
            Wrote::Masked,
            Wrote::Published,
            Wrote::Masked
        ],
        "the take, a run, a second run let go: its drop masks"
    );
}

#[test]
fn an_unmasked_bank_let_go_on_an_early_return_is_masked() {
    fn early(enable: &mut Enable) -> Result<(), ()> {
        let _unmasked = Masked::take(enable).publish(());
        Err(())
    }
    let mut enable = Enable::default();
    assert!(early(&mut enable).is_err());
    assert_eq!(enable.0, [Wrote::Masked, Wrote::Published, Wrote::Masked]);
}

/// An interrupt comes for no more units than a quarter of the ring and than an aggregate has, and never for more
/// than eight: a small ring does not run out before its server hears of it.
#[test]
fn an_interrupt_comes_before_the_ring_or_the_aggregate_is_over() {
    use RxUnitsPerInterrupt::{Eight, Four, One, Two};
    // The images of today: a ring of 32 and windows of 16 and 32.
    assert_eq!(units_per_interrupt::<32, 16>(), Eight);
    assert_eq!(units_per_interrupt::<32, 32>(), Eight);
    // Longer ones change nothing.
    assert_eq!(units_per_interrupt::<128, 64>(), Eight);
    // The ring is the shorter one.
    assert_eq!(units_per_interrupt::<31, 32>(), Four);
    assert_eq!(units_per_interrupt::<16, 8>(), Four);
    assert_eq!(units_per_interrupt::<8, 4>(), Two);
    assert_eq!(units_per_interrupt::<4, 4>(), One);
    // The aggregate is.
    assert_eq!(units_per_interrupt::<32, 7>(), Four);
    assert_eq!(units_per_interrupt::<32, 3>(), Two);
    assert_eq!(units_per_interrupt::<32, 1>(), One);
}
