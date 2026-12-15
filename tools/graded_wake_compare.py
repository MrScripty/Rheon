"""Compare all accepted wake impulses with the 2DBFS regional measurements.

Requires an existing graded step directory with --balance and at least two
simulated seconds. The additional floor pressure estimate uses the saved
one-second snapshots. It is distinct from the applied pressure impulse.
The endpoint U and V error split uses the same snapshots, with no attempt to
reconstruct the interval transport from time-averaged velocities.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

import backstep_wake
from backstep_compare import sampler
import graded_backstep_compare as graded
import graded_balance
from graded_balance_flux import check_flux


def snapshots(directory, window):
    """Keep the clock of each profile tied to the accepted balance rows."""
    c = graded.metadata(directory)
    centres = graded.centres(c)
    traces = {}
    for step, time, fields in graded.snapshots(c, centres):
        if (time - 1) % window == 0:
            mean = fields
        else:
            for key, values in fields.items():
                trace = mean[key]
                for i, value in enumerate(values):
                    trace[i] += (value - trace[i]) / ((time - 1) % window + 1)
        if time % window == 0:
            p = sampler([(c.x(i), v) for i, v in enumerate(mean["p_low"])])
            values = {
                (key, x): sampler(list(zip(centres, mean[key, x], strict=True)))
                for x in (4, 6, 10)
                for key in ("u", "v")
            }
            traces[time] = (step, p, values)
    return traces


def endpoint(wake, fields, x, y):
    """Split the signed difference -Uobs Vobs + Umodel Vmodel symmetrically."""
    result = dict(
        u=None,
        v=None,
        observed_u=None,
        observed_v=None,
        u_effect_pa=None,
        v_effect_pa=None,
    )
    if y < backstep_wake.HEIGHTS[0]:
        return result
    u, v = fields["u", x](y), fields["v", x](y)
    points = wake.profiles[x]
    um, vm = (sampler([(p.y, getattr(p, k)) for p in points])(y) for k in ("u", "v"))
    result.update(
        u=u,
        v=v,
        observed_u=um,
        observed_v=vm,
        u_effect_pa=-0.5 * (um - u) * (vm + v),
        v_effect_pa=-0.5 * (vm - v) * (um + u),
    )
    if not math.isclose(
        result["u_effect_pa"] + result["v_effect_pa"], u * v - um * vm, abs_tol=1e-14
    ):
        raise ValueError("Endpoint product split failed")
    return result


def compare(wake, directory, window):
    balances = graded_balance.summarize(directory, window)
    checks, worst = check_flux(directory)
    traces = snapshots(directory, balances[0]["duration_s"])
    results = []
    for row in balances:
        step, pressure, fields = traces[row["end_s"]]
        if step != row["last_step"]:
            raise ValueError("Snapshot and budget clocks differ")
        a, b, y = row["x0"], row["x1"], row["y"]
        proxy = (pressure(a) - pressure(b)) * y / (b - a)
        extra = {
            f"{side}_{key}": value
            for side, x in (("left", a), ("right", b))
            for key, value in endpoint(wake, fields, x, y).items()
        }
        result = dict(
            **row,
            floor_pressure_pa=proxy,
            run_flux_checks=checks,
            run_max_flux_error_m_s=worst,
            **wake.mean(a, b, y),
            **extra,
        )
        if not all(value is None or math.isfinite(value) for value in result.values()):
            raise ValueError("Nonfinite comparison")
        results.append(result)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--window", type=int, metavar="SECONDS")
    args = parser.parse_args()
    try:
        rows = compare(backstep_wake.load(args.reference), args.directory, args.window)
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
