//! Disjoint scratch writes on the caller's Rayon pool when `parallel` is enabled.
//! Small grids stay sequential. Reductions and cancellation callbacks retain
//! their original order on the calling thread.
use crate::observation::CalculationStage;
#[cfg(feature = "parallel")]
use rayon::prelude::*;

// A 16³ grid is cheaper to process without scheduler handoffs. Chunking limits
// handoffs on large grids while leaving enough tasks for desktop CPU pools.
#[cfg(feature = "parallel")]
const MIN_PARALLEL_VALUES: usize = 16 * 1024;
const CHUNK_VALUES: usize = 2048;

// Traverse arbitrary flat chunks as contiguous X-row fragments. Divide once
// per fragment rather than once per voxel, without restricting batch sizes.
pub(crate) fn for_each_row_mut<T, E>(
    mut values: &mut [T],
    mut start: usize,
    dimensions: [usize; 3],
    mut operation: impl FnMut(usize, [usize; 3], &mut [T]) -> Result<(), E>,
) -> Result<(), E> {
    let [nx, ny, _] = dimensions;
    while !values.is_empty() {
        let p = [start % nx, (start / nx) % ny, start / (nx * ny)];
        let count = (nx - p[0]).min(values.len());
        let (row, remaining) = values.split_at_mut(count);
        operation(start, p, row)?;
        start += count;
        values = remaining;
    }
    Ok(())
}

pub(crate) fn try_for_each_chunk_mut<T: Send, E: Send>(
    values: &mut [T],
    stage: CalculationStage,
    preferred: usize,
    operation: impl Fn(usize, &mut [T]) -> Result<(), E> + Send + Sync,
) -> Result<(), E> {
    #[cfg(feature = "parallel")]
    if values.len() >= minimum_parallel_values(stage) && rayon::current_num_threads() > 1 {
        let run = crate::scheduling::BatchRun::new(stage, values.len(), preferred);
        let result = values
            .par_chunks_mut(run.batch)
            .enumerate()
            .try_for_each(|(chunk, values)| operation(chunk * run.batch, values));
        if result.is_ok() {
            run.complete();
        }
        return result;
    }
    // Retain the serial loop shape: no scheduling or chunk boundaries.
    let _ = (stage, preferred);
    operation(0, values)
}

#[cfg(feature = "parallel")]
fn minimum_parallel_values(stage: CalculationStage) -> usize {
    // Neighbor searches do substantially more work per item than grid vector
    // passes, so sparse material scenes merit parallel work at a smaller size.
    match stage {
        CalculationStage::ParticleDensity | CalculationStage::ParticleForces => 512,
        _ => MIN_PARALLEL_VALUES,
    }
}

/// Call `change` with the number and the values of each row. A row holds
/// `stride` values, but the last one may be shorter.
pub(crate) fn for_each_row_of<T: Send>(
    values: &mut [T],
    stride: usize,
    change: impl Fn(usize, &mut [T]) + Sync,
) {
    #[cfg(feature = "parallel")]
    if values.len() >= MIN_PARALLEL_VALUES / 2 && rayon::current_num_threads() > 1 {
        let rows = CHUNK_VALUES.div_ceil(stride);
        let parts = values.par_chunks_mut(rows * stride).enumerate();
        parts.for_each(|(part, values)| {
            for (row, values) in values.chunks_mut(stride).enumerate() {
                change(part * rows + row, values);
            }
        });
        return;
    }
    for (row, values) in values.chunks_mut(stride).enumerate() {
        change(row, values);
    }
}

/// Results of `count` items that each cost far more than a scheduler
/// handoff, such as the shape of a cut cell, in their original order.
pub(crate) fn map_costly<T: Send>(count: usize, find: impl Fn(usize) -> T + Sync) -> Vec<T> {
    #[cfg(feature = "parallel")]
    if count > 1 && rayon::current_num_threads() > 1 {
        return (0..count).into_par_iter().map(&find).collect();
    }
    (0..count).map(find).collect()
}

/// Whether every value passes a cheap test.
pub(crate) fn all<T: Sync>(values: &[T], test: impl Fn(&T) -> bool + Sync) -> bool {
    #[cfg(feature = "parallel")]
    if values.len() >= MIN_PARALLEL_VALUES && rayon::current_num_threads() > 1 {
        return values
            .par_chunks(4 * CHUNK_VALUES)
            .all(|values| values.iter().all(&test));
    }
    values.iter().all(test)
}

/// First error of `test` in the order of the items, as in a serial loop. Each
/// item costs `weight` cheap operations.
pub(crate) fn check_each<E: Send>(
    count: usize,
    weight: usize,
    test: impl Fn(usize) -> Result<(), E> + Sync,
) -> Result<(), E> {
    let _ = weight;
    #[cfg(feature = "parallel")]
    if count.saturating_mul(weight) >= MIN_PARALLEL_VALUES && rayon::current_num_threads() > 1 {
        return (0..count)
            .into_par_iter()
            .with_min_len(CHUNK_VALUES.div_ceil(weight.max(1)))
            .find_map_first(|i| test(i).err())
            .map_or(Ok(()), Err);
    }
    (0..count).try_for_each(test)
}

/// Largest of `first` and all values, without those that are not a number.
pub(crate) fn maximum(first: f64, count: usize, value: impl Fn(usize) -> f64 + Sync) -> f64 {
    #[cfg(feature = "parallel")]
    if count >= MIN_PARALLEL_VALUES && rayon::current_num_threads() > 1 {
        return (0..count)
            .into_par_iter()
            .with_min_len(CHUNK_VALUES)
            .map(&value)
            .reduce(|| first, f64::max);
    }
    (0..count).map(value).fold(first, f64::max)
}

pub(crate) fn for_each_mut<T: Send>(
    values: &mut [T],
    offset: usize,
    operation: impl Fn(usize, &mut T) + Send + Sync,
) {
    let result: Result<(), std::convert::Infallible> = try_for_each_chunk_mut(
        values,
        CalculationStage::FieldUpdate,
        CHUNK_VALUES,
        |start, values| {
            let probe = crate::observation::WorkProbe::new(
                crate::observation::CalculationStage::FieldUpdate,
            );
            for (i, value) in values.iter_mut().enumerate() {
                probe.visit_index(offset + start + i);
                operation(start + i, value);
            }
            Ok(())
        },
    );
    match result {
        Ok(()) => (),
        Err(never) => match never {},
    }
}

pub(crate) fn for_each_pair_mut<T: Send, U: Send>(
    a: &mut [T],
    b: &mut [U],
    offset: usize,
    operation: impl Fn(usize, &mut T, &mut U) + Send + Sync,
) {
    assert_eq!(a.len(), b.len(), "paired simulation scratch lengths");
    #[cfg(feature = "parallel")]
    if a.len() >= MIN_PARALLEL_VALUES && rayon::current_num_threads() > 1 {
        let run =
            crate::scheduling::BatchRun::new(CalculationStage::FieldUpdate, a.len(), CHUNK_VALUES);
        a.par_chunks_mut(run.batch)
            .zip(b.par_chunks_mut(run.batch))
            .enumerate()
            .for_each(|(chunk, (a, b))| {
                let probe = crate::observation::WorkProbe::new(
                    crate::observation::CalculationStage::FieldUpdate,
                );
                for (i, (a, b)) in a.iter_mut().zip(b).enumerate() {
                    probe.visit_index(offset + chunk * run.batch + i);
                    operation(chunk * run.batch + i, a, b);
                }
            });
        run.complete();
        return;
    }
    let probe =
        crate::observation::WorkProbe::new(crate::observation::CalculationStage::FieldUpdate);
    for (i, (a, b)) in a.iter_mut().zip(b).enumerate() {
        probe.visit_index(offset + i);
        operation(i, a, b);
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;

    #[test]
    fn checks_and_maxima_match_a_serial_loop() {
        let count = 100_000;
        let test = |i: usize| if i % 30_011 == 30_010 { Err(i) } else { Ok(()) };
        let value = |i: usize| {
            if i == 5 {
                f64::NAN
            } else {
                ((i * 7919) % 100_003) as f64
            }
        };
        let run = || (check_each(count, 1, test), maximum(3., count, value));
        assert_eq!(run().0, Err(30_010));
        assert_eq!(run().1, (0..count).map(value).fold(3., f64::max));
        assert_eq!(check_each(10, 1, test), Ok(()));
        assert_eq!(maximum(3., 0, value), 3.);
        #[cfg(feature = "parallel")]
        for threads in [1, 4] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
            assert_eq!(pool.unwrap().install(run), run());
        }
    }

    #[test]
    fn row_fragments_cover_partial_first_and_last_rows_without_gaps() {
        let mut values = vec![usize::MAX; 31];
        let mut fragments = Vec::new();
        for_each_row_mut(&mut values, 7, [5, 3, 3], |start, p, values| {
            fragments.push((start, p, values.len()));
            for (i, value) in values.iter_mut().enumerate() {
                *value = start + i;
            }
            Ok::<(), ()>(())
        })
        .unwrap();
        assert_eq!(values, (7..38).collect::<Vec<_>>());
        assert_eq!(
            fragments,
            vec![
                (7, [2, 1, 0], 3),
                (10, [0, 2, 0], 5),
                (15, [0, 0, 1], 5),
                (20, [0, 1, 1], 5),
                (25, [0, 2, 1], 5),
                (30, [0, 0, 2], 5),
                (35, [0, 1, 2], 3)
            ]
        );
    }
}
