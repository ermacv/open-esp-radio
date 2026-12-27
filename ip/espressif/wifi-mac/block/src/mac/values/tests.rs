//! What the shared values admit, and a queue's place in the arrays.

use oer_portable_values_bounded::Index;

use super::MacTxQueueIndex;

#[test]
fn a_queue_and_its_number_name_each_other_and_its_banks_lie_in_reverse() {
    for (number, queue) in Index::<5>::every().zip(MacTxQueueIndex::ALL) {
        assert_eq!(MacTxQueueIndex::of(number), queue);
        assert_eq!(queue.index(), number);
        assert_eq!(queue.bank().get(), 7 - number.get());
    }
}
