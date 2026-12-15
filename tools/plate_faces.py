"""Recover span-mean MAC velocities at developing-plate snapshot times.

X-face rows carry the preceding column's top V at x_mid, blank at the inlet.
Backflow uses the negative part of span-mean outlet U, so opposing flows
within a span could cancel. Rates and wall force are instantaneous.
"""

from itertools import pairwise
from math import fsum, isfinite
from sys import float_info

from plate_balances import SPAN


def faces(layers, sample, columns):
    """Recover successive faces from their averages and known inlet and floor."""
    nx, ny = sample["nx"], sample["ny"]
    if len(layers) != ny or len(columns) != nx or any(len(c) != ny for c in columns):
        raise ValueError("Inconsistent plate snapshot dimensions")
    dx, dy = sample["length"] / nx, sample["height"] / ny
    re = sample["re_l"]
    key = {k: sample[k] for k in ("case", "step", "time")}

    def section(i, u, v_top):
        return dict(
            key,
            i=i,
            x=i * dx,
            u_first=u[0],
            u_top=u[-1],
            cf=4 * u[0] / (re * dy),
            re_theta=re * dy * fsum(speed * (1 - speed) for speed in u),
            flow_m3_s=SPAN * dy * fsum(u),
            x_mid=(i - 0.5) * dx if i else None,
            v_top=v_top,
            outlet_backflow_m3_s=None,
        )

    u = [layer["u"] for layer in layers]
    result = [section(0, u, None)]
    u_max = max(map(abs, u))
    v_max = div_max = 0.0
    for i, column in enumerate(columns, 1):
        v = 0.0
        for j, cell in enumerate(column):
            right = 2 * cell.u - u[j]
            above = 2 * cell.v - v
            # The span derivative vanishes on averaging over a periodic span.
            div = (right - u[j]) / dx + (above - v) / dy
            if not isfinite(div):
                raise ValueError(f"Nonfinite velocity reconstruction at {i - 1}, {j}")
            div_max = max(div_max, abs(div))
            u_max = max(u_max, abs(right))
            v_max = max(v_max, abs(above))
            u[j], v = right, above
        result.append(section(i, u, v))

    # Each recurrence can accumulate rounding errors over one line. The
    # logged divergence bounds every cell in the whole sample interval.
    slack = 16 * float_info.epsilon * (nx * u_max / dx + ny * v_max / dy)
    if div_max > sample["div_max"] + slack:
        raise ValueError(f"Step {sample['step']}: reconstructed divergence {div_max:g}")

    result[-1]["outlet_backflow_m3_s"] = SPAN * dy * fsum(-s for s in u if s < 0)
    top = SPAN * dx * fsum(r["v_top"] for r in result[1:])
    net = fsum((result[-1]["flow_m3_s"], top, -result[0]["flow_m3_s"]))
    # End faces each carry half a cell, including the prescribed inlet.
    mean_cf = fsum((a["cf"] + b["cf"]) / 2 for a, b in pairwise(result)) / nx
    for row in result:
        row.update(
            div_max=div_max,
            flow_residual_m3_s=net,
            endpoint_mean_cf=mean_cf,
            endpoint_wall_force_n=-0.5 * mean_cf * SPAN * sample["length"],
        )
    return result
