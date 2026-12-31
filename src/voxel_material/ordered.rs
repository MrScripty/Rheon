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
/// time. Items next to each other often cost the same, so larger pieces could
/// leave most of the work to one thread.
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
        for first in (0..count).step_by(length) {
            if cancelled() {
                return Err(E::cancelled());
            }
            let used = &mut batch[..length.min(count - first)];
            let shared = &*context;
            used.par_chunks_mut(grain).enumerate().for_each(|(k, out)| {
                for (i, slot) in out.iter_mut().enumerate() {
                    *slot = Some(find(shared, first + k * grain + i));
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

/// Items per block and blocks between two cancellation checks.
const BLOCK: usize = 1024;
const BLOCKS: usize = 128;

/// Visit every index with its own elements of two outputs. Each block of
/// indices starts from `init` and collects its own part. `merge` receives
/// the parts in order on the calling thread. The blocks do not depend on
/// the number of threads, so neither do rounded sums. Unlike in [in_order],
/// no work per item is left to the calling thread. The first error in the
/// order of the blocks is returned. Outputs of later items may have changed.
pub(super) fn in_blocks<A: Send, B: Send, P: Send>(
    a: &mut [A],
    b: &mut [B],
    cancelled: &mut impl FnMut() -> bool,
    init: impl Fn() -> P + Sync,
    visit: impl Fn(&mut P, usize, &mut A, &mut B) -> Result<(), Error> + Sync,
    mut merge: impl FnMut(P) -> Result<(), Error>,
) -> Result<(), Error> {
    assert_eq!(a.len(), b.len(), "paired outputs");
    let run = |first: usize, a: &mut [A], b: &mut [B]| {
        let mut part = init();
        for (i, (a, b)) in a.iter_mut().zip(b).enumerate() {
            visit(&mut part, first + i, a, b)?;
        }
        Ok::<_, Error>(part)
    };
    let batch = BLOCK * BLOCKS;
    #[cfg(feature = "parallel")]
    let mut parts: [Option<Result<P, Error>>; BLOCKS] = std::array::from_fn(|_| None);
    for (k, (a, b)) in a.chunks_mut(batch).zip(b.chunks_mut(batch)).enumerate() {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let first = k * batch;
        #[cfg(feature = "parallel")]
        if a.len() > BLOCK && rayon::current_num_threads() > 1 {
            use rayon::prelude::*;
            a.par_chunks_mut(BLOCK)
                .zip(b.par_chunks_mut(BLOCK))
                .zip(&mut parts[..])
                .enumerate()
                .for_each(|(j, ((a, b), part))| *part = Some(run(first + j * BLOCK, a, b)));
            for part in parts.iter_mut().filter_map(Option::take) {
                merge(part?)?;
            }
            continue;
        }
        let blocks = a.chunks_mut(BLOCK).zip(b.chunks_mut(BLOCK));
        for (j, (a, b)) in blocks.enumerate() {
            merge(run(first + j * BLOCK, a, b)?)?;
        }
    }
    Ok(())
}

/// Like [in_blocks] for whole or partial rows along x. `visit` receives the
/// position of the first element of its piece.
pub(super) fn in_rows<A: Send, B: Send, P: Send>(
    dims: [usize; 3],
    a: &mut [A],
    b: &mut [B],
    cancelled: &mut impl FnMut() -> bool,
    init: impl Fn() -> P + Sync,
    visit: impl Fn(&mut P, [usize; 3], &mut [A], &mut [B]) -> Result<(), Error> + Sync,
    mut merge: impl FnMut(P) -> Result<(), Error>,
) -> Result<(), Error> {
    const ROWS: usize = 8 * BLOCK;
    assert_eq!(a.len(), b.len(), "paired outputs");
    let [nx, ny, _] = dims;
    let run = |mut first: usize, mut a: &mut [A], mut b: &mut [B]| {
        let mut part = init();
        while !a.is_empty() {
            let x = first % nx;
            let len = (nx - x).min(a.len());
            let (row_a, rest_a) = a.split_at_mut(len);
            let (row_b, rest_b) = b.split_at_mut(len);
            visit(
                &mut part,
                [x, first / nx % ny, first / (nx * ny)],
                row_a,
                row_b,
            )?;
            (a, b) = (rest_a, rest_b);
            first += len;
        }
        Ok::<_, Error>(part)
    };
    #[cfg(feature = "parallel")]
    let mut parts: [Option<Result<P, Error>>; BLOCKS] = std::array::from_fn(|_| None);
    let batch = ROWS * BLOCKS;
    for (k, (a, b)) in a.chunks_mut(batch).zip(b.chunks_mut(batch)).enumerate() {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let first = k * batch;
        #[cfg(feature = "parallel")]
        if a.len() > ROWS && rayon::current_num_threads() > 1 {
            use rayon::prelude::*;
            a.par_chunks_mut(ROWS)
                .zip(b.par_chunks_mut(ROWS))
                .zip(&mut parts[..])
                .enumerate()
                .for_each(|(j, ((a, b), part))| *part = Some(run(first + j * ROWS, a, b)));
            for part in parts.iter_mut().filter_map(Option::take) {
                merge(part?)?;
            }
            continue;
        }
        for (j, (a, b)) in a.chunks_mut(ROWS).zip(b.chunks_mut(ROWS)).enumerate() {
            merge(run(first + j * ROWS, a, b)?)?;
        }
    }
    Ok(())
}

/// Set every value from its index.
pub(super) fn fill<T: Send>(
    values: &mut [T],
    cancelled: &mut impl FnMut() -> bool,
    find: impl Fn(usize) -> Result<T, Error> + Sync,
) -> Result<(), Error> {
    update(values, cancelled, |i, value| {
        *value = find(i)?;
        Ok(())
    })
}

/// Change every value on its own.
pub(super) fn update<T: Send>(
    values: &mut [T],
    cancelled: &mut impl FnMut() -> bool,
    change: impl Fn(usize, &mut T) -> Result<(), Error> + Sync,
) -> Result<(), Error> {
    let mut none = vec![(); values.len()]; // takes no memory
    let visit = |(): &mut (), i, value: &mut T, (): &mut ()| change(i, value);
    in_blocks(values, &mut none, cancelled, || (), visit, Ok)
}

/// Collect a part from each block of indices, as in [in_blocks].
pub(super) fn fold<P: Send>(
    count: usize,
    cancelled: &mut impl FnMut() -> bool,
    init: impl Fn() -> P + Sync,
    visit: impl Fn(&mut P, usize) -> Result<(), Error> + Sync,
    merge: impl FnMut(P) -> Result<(), Error>,
) -> Result<(), Error> {
    let [mut a, mut b] = [vec![(); count], vec![(); count]]; // takes no memory
    let visit = |part: &mut P, i, (): &mut (), (): &mut ()| visit(part, i);
    in_blocks(&mut a, &mut b, cancelled, init, visit, merge)
}

/// Compensated sum of one value for each index. The blocks do not depend on
/// the number of threads, and neither does the result.
pub(super) fn total(
    count: usize,
    cancelled: &mut impl FnMut() -> bool,
    value: impl Fn(usize) -> Result<f64, Error> + Sync,
) -> Result<f64, Error> {
    let mut sum = super::Compensated::default();
    fold(
        count,
        cancelled,
        super::Compensated::default,
        |part, i| part.add(value(i)?),
        |part| {
            sum.add(part.total)?;
            sum.add(part.correction)
        },
    )?;
    sum.total()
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
    fn blocks_give_the_same_bits_and_errors_on_any_number_of_threads() {
        let count = 2 * BLOCK * BLOCKS + 77;
        let run = |threads, broken: usize| {
            pool(threads, || {
                let mut squares = vec![0; count];
                let mut inverses = vec![0.; count];
                let mut total = 0.1;
                let result = in_blocks(
                    &mut squares,
                    &mut inverses,
                    &mut || false,
                    || 0.,
                    |sum, i, square, inverse| {
                        if i >= broken && i % 5 == 0 {
                            return Err(Error::InvalidFraction { cell: i });
                        }
                        *square = i * i;
                        *inverse = 1. / (i + 1) as f64;
                        *sum += *inverse;
                        Ok(())
                    },
                    |sum| {
                        total += sum;
                        Ok(())
                    },
                );
                let filled = squares.iter().enumerate().all(|(i, &v)| v == i * i);
                assert_eq!(filled, broken == usize::MAX);
                (result, total.to_bits())
            })
        };
        for broken in [usize::MAX, 3 * BLOCK + 3, 1] {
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
