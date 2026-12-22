//! Each wet control needs a physical route to the ordinary MAC graph.
//! Elimination uses a different connectivity relation. A single occupied
//! part transmits pressure through that graph but has no jump of its own.
use super::{Budget, Error, MAX_PARTS, Panel, Row};

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn unite(parent: &mut [usize], [a, b]: [usize; 2]) {
    let i = root(parent, a);
    let j = root(parent, b);
    parent[i.max(j)] = i.min(j);
}

pub(super) fn clusters(
    rows: &mut [Row],
    panels: &[Panel],
    budget: &Budget,
    cancel: &mut impl FnMut() -> bool,
) -> Result<usize, Error> {
    if rows.is_empty() {
        return Ok(0);
    }
    // This scratch is released before any dense block is allocated.
    let mut temporary = Budget {
        used: budget.used,
        limit: budget.limit,
    };
    let n = rows
        .len()
        .checked_mul(MAX_PARTS)
        .and_then(|x| x.checked_add(1))
        .ok_or(Error::CapacityOverflow)?;
    let mut parent = temporary.array::<usize>(n)?;
    for (i, p) in parent.iter_mut().enumerate() {
        *p = i;
    }
    // Node zero represents the bulk fluid. Keep disconnected parts of
    // the same voxel distinct until a nonzero aperture joins them.
    let node = |i: usize, k: usize| 1 + i * MAX_PARTS + k;
    for (i, panel) in panels.iter().enumerate() {
        if i % 1024 == 0 && cancel() {
            return Err(Error::Cancelled);
        }
        if panel.weight > 0. {
            unite(
                &mut parent,
                panel.ports.map(|p| p.index.map_or(0, |r| node(r, p.part))),
            );
        }
    }
    for (i, row) in rows.iter().enumerate() {
        for (k, &v) in row.volume.iter().enumerate() {
            if v > 0. && root(&mut parent, node(i, k)) != 0 {
                return Err(Error::DisconnectedFluid);
            }
        }
    }
    let parent = &mut parent[..rows.len()];
    for (i, p) in parent.iter_mut().enumerate() {
        *p = i;
    }
    for (i, panel) in panels.iter().enumerate() {
        if i % 1024 == 0 && cancel() {
            return Err(Error::Cancelled);
        }
        if panel.weight > 0.
            && let [Some(a), Some(b)] = panel.ports.map(|p| p.index)
            && rows[a].jumps > 0
            && rows[b].jumps > 0
        {
            unite(parent, [a, b]);
        }
    }
    let mut count = 0;
    for i in 0..rows.len() {
        if rows[i].jumps == 0 {
            continue;
        }
        let first = root(parent, i);
        // The smallest row index is the representative and is assigned
        // its compact cluster number before any of its children.
        if first == i {
            rows[i].cluster = count;
            count += 1;
        } else {
            rows[i].cluster = rows[first].cluster;
        }
    }
    Ok(count)
}
