//! What the shared values admit, and a queue's place in the arrays.

use super::MacTxQueueIndex;

#[test]
fn a_queue_s_number_is_below_four_and_its_banks_lie_in_reverse() {
    for number in 0..=u8::MAX {
        let queue = MacTxQueueIndex::new(number.into());
        assert_eq!(queue.is_some(), number < 4, "{number}");
        if let Some(queue) = queue {
            assert_eq!(queue.get(), number.into());
            assert_eq!(queue.bank().get(), usize::from(3 - number));
        }
    }
    assert!(MacTxQueueIndex::new(u32::MAX).is_none());
}
