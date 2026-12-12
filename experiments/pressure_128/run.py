# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy>=2,<3", "scipy>=1.13,<2"]
# ///
"""Run standalone pressure experiments. Each output line is a verified JSON result."""

import argparse
import json
from time import perf_counter

import numpy as np

from grid import Fixture
import interface
import multigrid
import tensor_train
import transform


CASES = {
    "transform": "layers",
    "multigrid": "sphere",
    "mixed": "sphere",
    "qtt": "uniform",
    "interface": "sphere",
}


def run(method, fixture):
    start = perf_counter()
    if method == "transform":
        pressure, details = transform.solve(fixture)
    elif method == "qtt":
        pressure, details = tensor_train.solve(fixture)
    elif method == "interface":
        pressure, details = interface.solve(fixture)
    else:
        precision = np.float32 if method == "mixed" else np.float64
        pressure, details = multigrid.solve(fixture, precision)
    elapsed = perf_counter() - start
    return {
        "method": method,
        "size": fixture.n,
        "solve_seconds": elapsed,
        **details,
        **fixture.verify(pressure),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--method", choices=["all", *CASES], default="all")
    parser.add_argument("--size", type=int, choices=(8, 16, 32, 64, 128), default=32)
    parser.add_argument(
        "--fixture",
        choices=("uniform", "layers", "sphere", "diffuse", "bubble"),
        help="override the method's default case for a single-method run",
    )
    parser.add_argument("--repeat", type=int, default=1)
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    if args.fixture and args.method == "all":
        parser.error("--fixture requires a single method")
    methods = list(CASES) if args.method == "all" else [args.method]
    for trial in range(args.repeat):
        for method in methods if trial % 2 == 0 else reversed(methods):
            case = args.fixture or CASES[method]
            result = run(method, Fixture(args.size, case))
            print(
                json.dumps(
                    dict(trial=trial + 1, fixture=case, **result), allow_nan=False
                ),
                flush=True,
            )


if __name__ == "__main__":
    main()
