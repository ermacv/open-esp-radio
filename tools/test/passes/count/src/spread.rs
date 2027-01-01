//! Work spread over the cores, whose results stand in the order of the work.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::Result;

/// The cores that this computer gives.
pub(crate) fn cores() -> NonZeroUsize {
    std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN)
}

/// What `does` makes of each of `work`, in its order, on `workers` threads. Each takes the next piece as it has done one, from
/// the end on: a report goes from the small to the whole, and a long piece that begins last is waited for alone.
///
/// # Errors
///
/// A worker panicked.
pub(crate) fn spread<T: Sync, R: Send>(
    work: &[T],
    workers: NonZeroUsize,
    does: impl Fn(&T) -> R + Sync,
) -> Result<Vec<R>> {
    let next = AtomicUsize::new(0);
    let one = || {
        let mut done = Vec::new();
        loop {
            let taken = next.fetch_add(1, Ordering::SeqCst).saturating_add(1);
            let Some(at) = work.len().checked_sub(taken) else {
                return done;
            };
            let Some(piece) = work.get(at) else {
                return done;
            };
            done.push((at, does(piece)));
        }
    };
    let mut done = Vec::with_capacity(work.len());
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..workers.get().min(work.len()))
            .map(|_| scope.spawn(one))
            .collect();
        for worker in workers {
            done.extend(worker.join().map_err(|_| "a worker panicked")?);
        }
        Ok::<_, &str>(())
    })?;
    done.sort_by_key(|(at, _)| *at);
    Ok(done.into_iter().map(|(_, result)| result).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However many workers there are, each piece is done once, its result is the one that a single worker makes, and it
    /// stands where the piece does.
    #[test]
    fn the_results_and_their_order_are_those_of_one_worker() {
        let work: Vec<u64> = (0..200).collect();
        let does = |piece: &u64| {
            // Neighbors take times far apart, so that with several workers they do not end as they began.
            let turns = piece % 9 * 4_000;
            (0..turns).fold(3 * piece, |sum, turn| {
                std::hint::black_box(sum ^ turn ^ turn)
            })
        };
        let expected: Vec<u64> = work.iter().map(|piece| 3 * piece).collect();
        for workers in [1, 2, 7, 300] {
            let workers = NonZeroUsize::new(workers).unwrap();
            assert_eq!(spread(&work, workers, does).unwrap(), expected);
        }
        assert!(spread(&[], cores(), does).unwrap().is_empty());
    }
}
