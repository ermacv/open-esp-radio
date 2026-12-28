//! A task's turn, given up.

use core::future::poll_fn;
use core::task::Poll;

/// Let the others of this task's executor have their turn.
pub(crate) async fn give_way() {
    let mut gave = false;
    poll_fn(|cx| {
        if gave {
            return Poll::Ready(());
        }
        gave = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}
