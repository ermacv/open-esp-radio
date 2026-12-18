use super::{TxQueue, TxQueues, TxStopReset};
use crate::types::MacTxQueueIndex;

#[test]
fn each_queue_marker_names_its_own_index() {
    assert_eq!(
        [
            super::Queue0::INDEX,
            super::Queue1::INDEX,
            super::Queue2::INDEX,
            super::Queue3::INDEX,
        ],
        [
            MacTxQueueIndex::Zero,
            MacTxQueueIndex::One,
            MacTxQueueIndex::Two,
            MacTxQueueIndex::Three,
        ]
    );
}

#[test]
fn the_reset_after_a_stop_takes_the_four_idle_rights_of_its_opening() {
    TxStopReset { _private: () }.retire(TxQueues::opened());
}
