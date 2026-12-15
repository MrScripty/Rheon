"""Compare two-slope prism shear at the viscous stage and on mean fields.

The independent construction below uses the diamond's absolute coordinates,
without fitting either plane to the measured wall normals. Velocities from
--fields are endpoint means. Neither proxy is a time average of power.
"""

import math

import numpy as np

import cut_prism_history
import prism_corner_work
import prism_flux
import prism_stage_work as stage


def _face(n, fixed, start):
    """Wet length fraction and conditional mean offset (m) on a unit face.

    The fixed coordinate and interval start are signed offsets in voxel
    widths from the diamond centre.
    For a fixed coordinate s, the wet part has |t| > N R - |s|. On the
    positive and negative halves, the height is affine in |t|, so its
    midpoint value gives the exact integral on each clipped interval.
    """
    depth = n * prism_flux._R - abs(fixed)
    width = moment = 0.0
    for lo, hi in ((start, start + 1), (-start - 1, -start)):
        lo = max(lo, depth, 0.0)
        if hi > lo:
            width += hi - lo
            moment += (hi - lo) * (0.5 * (lo + hi) - depth)
    if width <= prism_flux._ROUND:
        return 0.0, None
    return width, moment / (math.sqrt(2) * n * width)


def _weights(means):
    """The smallest common offset must lie in both component intervals."""
    available = [[v for v in pair if v is not None] for pair in means]
    if not all(available):
        return None
    distance = max(map(min, available))
    tol = 1e-10 * distance
    if distance <= 0 or distance > min(map(max, available)) + tol:
        return None
    high = []
    for low, up in means:
        if low is None or up is None:
            high.append(float(low is None))
        elif abs(low - up) <= tol:
            high.append(0.5)
        else:
            high.append(min(1.0, max(0.0, (distance - low) / (up - low))))
    return distance, np.array(high)


def _sample(n, center, field, data, segments, i, j):
    """Recreate one shared velocity pair from the two aperture rows."""
    x, y = i - n * center, j - 0.5 * n
    means, samples = [], []
    for axis, (fixed, start, component) in enumerate(((x, y, "u"), (y, x, "v"))):
        faces = j + axis * np.arange(2), i + (1 - axis) * np.arange(2)
        widths, offsets = zip(*(_face(n, fixed + side, start) for side in (0, 1)))
        aperture = data[("ax", "ay")[axis]][faces]
        if np.any((aperture == 0) != (np.array(widths) == 0)):
            raise ValueError("Mismatched open face at tip")
        stage._check(aperture, widths, "tip aperture")
        means.append(offsets)
        measured = data[field.window + "_" + component][faces]
        ref = np.zeros(2)
        active = aperture > 0
        if active.any():
            ref[active] = prism_flux._sample(
                "diamond",
                n,
                center,
                field,
                axis,
                *(column[faces][active] for column in segments[axis]),
            )
        samples.append((measured, ref))
    blend = _weights(means)
    if blend is None:
        return None
    distance, high = blend
    weights = np.column_stack((1 - high, high))
    velocity = np.einsum("as,afs->fa", weights, samples)
    return distance, velocity


def _evaluate(n, center, field, data, p, measurements, enabled):
    area = np.hypot(*p[:, 4:6].T)
    tangent = np.column_stack((-p[:, 5], p[:, 4])) / area[:, None]
    distance = np.zeros(len(p))
    velocity = np.zeros((len(p), 2, 2))
    outer = np.zeros(len(p), bool)
    segments = [prism_flux._segments("diamond", n, center, axis) for axis in (0, 1)]
    for i, j in np.unique(p[:, :2].astype(int), axis=0):
        mask = (p[:, 0] == i) & (p[:, 1] == j)
        signs = np.sign(p[mask, 4:6])
        if len(signs) != 2 or np.dot(*signs) != 0:
            raise ValueError("Expected two orthogonal wall fragments")
        # Sum of the incident normals selects a vertex of the diamond.
        direction = signs.mean(axis=0)
        outer[mask] = direction[1] != 0
        tip = np.array([n * center, n / 2]) + n * prism_flux._R * direction
        if np.any(tip <= (i, j)) or np.any(tip >= (i + 1, j + 1)):
            raise ValueError("Tip is not inside the mixed cell")
        sample = _sample(n, center, field, data, segments, i, j)
        if sample is not None:
            distance[mask], velocity[mask] = sample

    eligible = distance > 0
    active = eligible & enabled
    mu = prism_corner_work._MU
    k = np.divide(mu * area, distance, where=eligible, out=np.zeros_like(area))
    speed = np.einsum("pfa,pa->fp", velocity, tangent)
    trial = k * speed
    shear = area * measurements[:, :, 1].mean(axis=1)
    power = measurements[:, :, 4].sum(axis=1)
    # For each active patch F(t) = k t_hat s(t), W(t) = k s(t)^2.
    # Cauchy gives |mean F|² <= k mean W without knowing stage velocities.
    tractions = measurements[:, :, 1:3]
    lower = (distance * area * active / (4 * mu))[:, None] * np.sum(
        tractions**2, axis=2
    )
    observed = measurements[:, :, 4]
    if np.any(lower > observed + 1e-13 + 1e-9 * observed):
        raise ValueError("Insufficient stage work for mean wedge traction")
    return (
        outer,
        eligible,
        active,
        dict(
            area_m2=area,
            eligible_area_m2=eligible * area,
            shear_n=shear,
            shear_w=power,
            active_shear_n=active * shear,
            active_w=active * power,
            lower_w=lower.sum(axis=1),
            max_abs_shear_n=active * abs(tangent[:, 0]) * np.sqrt(k * power),
            proxy_shear_n=trial[0] * tangent[:, 0],
            proxy_w=trial[0] * speed[0],
            ref_proxy_shear_n=trial[1] * tangent[:, 0],
            ref_proxy_w=trial[1] * speed[1],
        ),
    )


def compare(work_path, history_path, data, field):
    """Compare one window of prism_pressure._read data and a fitted field.

    Only two-plane cells enter. all covers the full diamond. outer selects
    the Y tips, fixed and two clip those tips at 1/16 m and 2/N respectively.
    Report full-span signed X shear in N, power in W and area in m². The
    two proxy estimates apply the proposed operator to eligible mixed cells
    on both control and wedge runs. lower_w bounds the dissipated power
    active_w from below. max_abs_shear_n bounds the magnitude of the signed
    sum active_shear_n from above. These bounds apply only to active rows.
    With no active rows those fields are zero placeholders.
    """
    window = field.window
    history = cut_prism_history.production(history_path)
    run = history[0]
    n = run["n"]
    shift = run["shift_x_cells"] / n
    if (
        run["shape"] != "diamond"
        or field.case.shape != "diamond"
        or not math.isclose(field.case.shift_m, shift, abs_tol=1e-13, rel_tol=0)
        or field.case.steps % run["steps"]
        or window not in stage._WINDOWS
    ):
        raise ValueError("Expected a matching diamond field and clock")
    for key in (
        "n",
        "steps",
        "shift_x_cells",
        "ax",
        "ay",
        window + "_u",
        window + "_v",
    ):
        a = data.get(key)
        if np.shape(a) != (n, 2 * n) or not np.isfinite(a).all():
            raise ValueError("Invalid mean field " + key)
        if key in run and np.any(a != run[key]):
            raise ValueError("Mismatched mean field " + key)
    # Independently validate work and history, including force partitions,
    # repeated layers, traction directions, and leg power bounds.
    checked = stage.compare(work_path, history_path)[window]
    p, samples = stage._read(work_path, run)
    _, inverse, counts = np.unique(
        p[:, :2], axis=0, return_inverse=True, return_counts=True
    )
    mixed = counts[inverse.reshape(-1)] > 1
    p = p[mixed]
    center = 0.75 + shift
    enabled = run["scheme"].endswith("-wedge")
    outer, eligible, active, values = _evaluate(
        n,
        center,
        field,
        data,
        p,
        samples[mixed, :, stage._WINDOWS.index(window)],
        enabled,
    )
    area = values["area_m2"]
    arc = math.sqrt(2) * (p[:, 2] - center)
    regions = dict(
        all=np.ones(len(p)),
        outer=outer.astype(float),
        fixed=stage._overlap(arc, area, -1 / 16, 1 / 16),
        two=stage._overlap(arc, area, -2 / n, 2 / n),
    )
    result = {}
    for name, weight in regions.items():
        mask = weight > 0
        row = dict(
            patches=int(mask.sum()),
            eligible_patches=int(eligible[mask].sum()),
            active_patches=int(active[mask].sum()),
        )
        row.update({key: float(weight @ v) for key, v in values.items()})
        if not all(map(math.isfinite, row.values())):
            raise ValueError("Nonfinite wedge comparison")
        if name != "outer":
            for key in ("area_m2", "shear_n", "shear_w"):
                stage._check(row[key], checked[name + "_mixed"][key], "mixed " + key)
        result[name] = row
    return result
