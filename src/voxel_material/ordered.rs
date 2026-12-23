//! Evaluate many items in parallel and use the results one by one in their
//! original order. Sums, writes and errors then match a serial loop exactly
//! and do not depend on the number of threads.
use super::VoxelMaterialError as Error;

/// Upper bound of the scratch for one batch of results.
#[cfg(feature = "parallel")]
const BATCH_BYTES: usize = 4 << 20;
/// Items between two cancellation checks at most.
const BATCH: usize = 32 * 1024;
/// Smallest group of cheap items worth handing to another thread.
const CHUNK: usize = 128;

/// Errors of the loop itself.
pub(crate) trait LoopError: Send {
    fn cancelled() -> Self;
    // A serial loop needs no memory.
    #[cfg_attr(not(feature = "parallel"), expect(dead_code))]
    fn allocation_failed() -> Self;
}

impl LoopError for Error {
    fn cancelled() -> Self {
        Self::Cancelled
    }
    fn allocation_failed() -> Self {
        Self::AllocationFailed
    }
}

/// Call `add` with the result of `find` for every index in `0..count`.
///
/// `find` may run on any thread and before earlier results are added. It
/// must therefore not read what `add` changes in the context. The first
/// error in the order of the indices is returned.
pub(super) fn in_order<C: Sync + ?Sized, T: Send>(
    context: &mut C,
    count: usize,
    cancelled: &mut impl FnMut() -> bool,
    find: impl Fn(&C, usize) -> Result<T, Error> + Sync,
    add: impl FnMut(&mut C, usize, T) -> Result<(), Error>,
) -> Result<(), Error> {
    in_order_by(CHUNK, context, count, cancelled, find, add)
}

/// Like [in_order] for expensive items. Threads take `grain` of them at a
/// time.
pub(crate) fn in_order_by<C: Sync + ?Sized, T: Send, E: LoopError>(
    grain: usize,
    context: &mut C,
    count: usize,
    cancelled: &mut impl FnMut() -> bool,
    find: impl Fn(&C, usize) -> Result<T, E> + Sync,
    mut add: impl FnMut(&mut C, usize, T) -> Result<(), E>,
) -> Result<(), E> {
    #[cfg(not(feature = "parallel"))]
    let _ = grain;
    #[cfg(feature = "parallel")]
    if count > grain && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        let size = size_of::<Option<Result<T, E>>>();
        // Results can own memory that `size` does not include. Keep fewer
        // of them at once if they are expensive to find.
        let length = (BATCH_BYTES / size)
            .clamp(CHUNK, BATCH)
            .min(grain.saturating_mul(512))
            .min(count);
        let mut batch = Vec::new();
        batch
            .try_reserve_exact(length)
            .map_err(|_| E::allocation_failed())?;
        batch.resize_with(length, || None);
        let chunk = (length / (4 * rayon::current_num_threads())).max(grain);
        for first in (0..count).step_by(length) {
            if cancelled() {
                return Err(E::cancelled());
            }
            let used = &mut batch[..length.min(count - first)];
            let shared = &*context;
            used.par_chunks_mut(chunk).enumerate().for_each(|(k, out)| {
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = Some(find(shared, first + k * chunk + i));
                }
            });
            for (i, slot) in used.iter_mut().enumerate() {
                if let Some(value) = slot.take() {
                    add(context, first + i, value?)?;
                }
            }
        }
        return Ok(());
    }
    for i in 0..count {
        if i % BATCH == 0 && cancelled() {
            return Err(E::cancelled());
        }
        let value = find(context, i)?;
        add(context, i, value)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "parallel"))]
mod tests {
    use super::*;

    fn pool<T: Send>(threads: usize, run: impl FnOnce() -> T + Send) -> T {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(run)
    }

    #[test]
    fn results_errors_and_sums_match_a_serial_loop() {
        let count = 3 * BATCH + 77;
        let run = |threads, broken: usize| {
            pool(threads, || {
                let mut sum = (0.1, 0);
                let result = in_order(
                    &mut sum,
                    count,
                    &mut || false,
                    |_, i| {
                        if i >= broken && i % 5 == 0 {
                            return Err(Error::InvalidFraction { cell: i });
                        }
                        Ok(1. / (i + 1) as f64)
                    },
                    |sum, i, value| {
                        assert_eq!(sum.1, i);
                        *sum = (sum.0 + value, i + 1);
                        Ok(())
                    },
                );
                (result, sum.0.to_bits(), sum.1)
            })
        };
        for broken in [usize::MAX, BATCH + 3, 1] {
            assert_eq!(run(1, broken), run(4, broken));
        }
        assert_eq!(run(4, 1).0.unwrap_err(), Error::InvalidFraction { cell: 5 });
    }

    #[test]
    fn cancellation_stops_between_batches() {
        for threads in [1, 4] {
            let (result, added) = pool(threads, || {
                let mut added = 0;
                let mut calls = 0;
                let mut cancel = || {
                    calls += 1;
                    calls == 2
                };
                let find = |_: &usize, _| Ok(());
                let result = in_order(&mut added, 4 * BATCH, &mut cancel, find, |n, _, ()| {
                    *n += 1;
                    Ok(())
                });
                (result, added)
            });
            assert_eq!(result, Err(Error::Cancelled));
            assert_eq!(added, BATCH);
        }
    }
}
