use oer_portable_machine_model::{JournalLog, OneBlock, Width};
use oer_portable_values_address_space::Address;
use oer_portable_values_bounded::bits::U16;

use super::*;

const SIZE: usize = 128;
const FIRST: u32 = 0x100;
const STEP: u32 = 12;

/// Descriptors `STEP` apart from `FIRST` on, each with what its buffer got.
struct List {
    descriptors: RefCell<Vec<(WifiRxDmaDescriptorControl, u32, Vec<u8>)>>,
    /// The one whose buffer the CPU has.
    taken: Cell<Option<usize>>,
}

const fn at(index: usize) -> u32 {
    FIRST + index as u32 * STEP
}

fn index(at: u32) -> Option<usize> {
    let inside = at.checked_sub(FIRST)?;
    inside
        .is_multiple_of(STEP)
        .then_some((inside / STEP) as usize)
}

impl Reached for List {
    fn descriptor(&self, at: u32) -> Option<(WifiRxDmaDescriptorControl, u32)> {
        let list = self.descriptors.borrow();
        list.get(index(at)?)
            .map(|(control, link, _)| (*control, *link))
    }
    fn complete(
        &self,
        at: u32,
        octets: &[u8],
        control: WifiRxDmaDescriptorControl,
    ) -> Result<(), Refused> {
        let at = index(at).ok_or(Refused::Outside)?;
        if self.taken.get() == Some(at) {
            return Err(Refused::NotLent);
        }
        let mut list = self.descriptors.borrow_mut();
        let (word, _, buffer) = list.get_mut(at).ok_or(Refused::Outside)?;
        (*word, *buffer) = (control, octets.to_vec());
        Ok(())
    }
}

fn region() -> Region {
    let block = offset!(oer_ip_espressif_wifi_mac_block::registers::SIZE);
    Region::new("WIFI_MAC", Address::new(0x1000), block).expect("the block's region")
}

/// The walker enabled over four armed descriptors, each linked to the next and the last to none.
fn walks() -> (Log, Rc<List>) {
    let armed = WifiRxDmaDescriptorControl::ZERO
        .with_size(U16::constant::<{ SIZE as u16 }>())
        .with_owner();
    let links = [at(1), at(2), at(3), 0];
    let list = Rc::new(List {
        descriptors: RefCell::new(links.map(|link| (armed, link, Vec::new())).to_vec()),
        taken: Cell::new(None),
    });
    let log = Log::new(MacReceiveWalker::new(
        region(),
        Rc::clone(&list),
        OneBlock(&oer_ip_espressif_testing_words::WIFI_MAC),
    ));
    assert_eq!(
        log.answers().air(&[1; 100], Air::Unacknowledged),
        Fate::Lost,
        "it is off"
    );
    write(&log, BASE, at(0));
    write(&log, CONTROL, rx_control::WALKER_ENABLE_MASK);
    (log, list)
}

type Log = JournalLog<MacReceiveWalker<Rc<List>, OneBlock>>;

fn write(log: &Log, offset: Offset, value: u32) {
    // The memory is made at the first write.
    let _made = log.block(region(), 0);
    let (block, offset) = log
        .block_at(region().base().checked_add(offset).unwrap())
        .unwrap();
    log.write_at(block, offset, Width::Word, value);
}

#[test]
fn a_frame_goes_into_as_many_descriptors_as_it_takes_and_the_last_is_done() {
    let (log, list) = walks();
    let walker = log.answers();
    let unit: Vec<u8> = (0..200).collect();
    assert_eq!(walker.air(&unit, Air::Addressed), Fate::Stored);
    let list = list.descriptors.borrow();
    assert_eq!([&list[0].2[..], &list[1].2[..]].concat(), unit);
    assert!(!list[0].0.rx_done(), "a continuation reads as an armed one");
    assert!(list[1].0.rx_done() && list[1].0.owner());
    assert_eq!(usize::from(list[1].0.length()), 200 - SIZE);
    assert_eq!((walker.last.get(), walker.next.get()), (at(1), at(2)));
}

#[test]
fn a_zero_link_takes_what_nobody_acknowledges_and_the_doorbell_sends_it_on() {
    let (log, list) = walks();
    let walker = log.answers();
    for _ in 0..3 {
        assert_eq!(walker.air(&[1; 100], Air::Addressed), Fate::Stored);
    }
    assert_eq!(walker.air(&[2; 100], Air::Addressed), Fate::Lost);
    assert_eq!(
        walker.air(&[2; 200], Air::Unacknowledged),
        Fate::Lost,
        "it does not fit"
    );
    assert_eq!(walker.air(&[2; 100], Air::Unacknowledged), Fate::Stored);
    assert_eq!((walker.last.get(), walker.next.get()), (at(3), 0));
    let doorbell = rx_control::WALKER_ENABLE_MASK | rx_control::APPEND_DESCRIPTOR_RELOAD_MASK;
    write(&log, CONTROL, doorbell);
    assert_eq!(walker.next.get(), 0, "nothing is linked behind it");
    {
        let mut list = list.descriptors.borrow_mut();
        list[3].1 = at(0);
        let armed = list[0].0.without_rx_done();
        list[0].0 = armed;
    }
    assert_eq!(
        walker.air(&[3; 100], Air::Addressed),
        Fate::Lost,
        "it stands until it is rung"
    );
    write(&log, CONTROL, doorbell);
    assert_eq!(walker.next.get(), at(0));
}

#[test]
fn a_buffer_that_was_taken_back_is_not_written_and_that_is_told() {
    let (log, list) = walks();
    let walker = log.answers();
    list.taken.set(Some(0));
    assert_eq!(walker.air(&[1; 100], Air::Addressed), Fate::Lost);
    assert_eq!(walker.refused(), [Refused::NotLent]);
    assert!(!list.descriptors.borrow()[0].0.rx_done());
}
