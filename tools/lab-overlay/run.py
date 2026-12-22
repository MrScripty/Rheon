#!/usr/bin/env python3
"""Run the local 3D preview or build independent PLIC recorders in Rheon/.generated/."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
PLAY = Path("surrogate/playground")
RECORDERS = {
    "interactions": "interactions/capture.rs",
    "breadth": "breadth/capture.rs",
    "drift": "drift/capture.rs",
    "drain": "drift/drain.rs",
}
CHECKS = (
    "interactions/__init__.py",
    "interactions/audit.py",
    "interactions/record.py",
    "interactions/scenes.py",
    "breadth/__init__.py",
    "breadth/record.py",
    "breadth/scenes.py",
    "drift/data.py",
)
FILES = [
    "surrogate/__init__.py",
    "surrogate/tests/__init__.py",
    "surrogate/tests/test_rheon_live.py",
    "surrogate/tests/browser_playground.cjs",
    *(
        PLAY / name
        for name in (
            "__init__.py",
            "live_simulation.py",
            "moving_solids.py",
            "server.py",
            "README.md",
        )
    ),
    *(
        PLAY / "static" / name
        for name in (
            "moving-solids.html",
            "moving-solids.css",
            "moving-solids.mjs",
            "style.css",
            "live-planar-view.mjs",
            "live-volume.mjs",
            "liquid-volume-view.mjs",
            "liquid-volume.mjs",
            "voxel-dimensions.mjs",
            "voxel-interface.mjs",
        )
    ),
]


def stage(lab, dest, files, patches):
    for name in files:
        src, out = lab / name, dest / name
        if src.resolve(strict=True) != src or not src.is_file():
            raise ValueError(f"Expected a regular Lab source file at {src}")
        out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, out)
    # Run outside any enclosing Git worktree. Never apply to the Lab or Rheon index.
    env = {"PATH": os.environ["PATH"], "GIT_CEILING_DIRECTORIES": str(dest.parent)}
    for patch in patches:
        subprocess.run(["git", "apply", HERE / patch], cwd=dest, env=env, check=True)


def check_paddle():
    from surrogate.playground.live_simulation import LiveSimulations

    live = LiveSimulations()
    try:
        result = live.request(
            dict(
                action="start",
                solver="rheon",
                pressure="multigrid",
                scene="grid3d-paddle",
                grid=24,
                degrees=90,
            )
        )
        model, water = result["model"], result["diagnostics"]["water_m3"]
        if (
            model["grid"] != [24, 9, 24]
            or model["solver"] != "Rheon · solid blade PLIC"
            or not math.isclose(water, 0.06005, rel_tol=0, abs_tol=1e-12)
        ):
            raise RuntimeError(
                f"Unexpected paddle {model['solver']!r}, {model['grid']}, "
                f"{water} m³. Set RHEON_VOXEL_LIVE to the solid-blade build."
            )
        print("Rheon · solid blade PLIC    24 × 9 × 24    0.06005 m³", flush=True)
    finally:
        live.reap(all_runs=True)


def run(args):
    from surrogate.playground.server import HOST, serve

    if HOST != "127.0.0.1":
        raise RuntimeError("The Lab server must bind to IPv4 loopback.")
    check_paddle()
    if args.check:
        suite = unittest.defaultTestLoader.loadTestsFromName(
            "surrogate.tests.test_rheon_live"
        )
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        if not result.wasSuccessful() or result.skipped or result.testsRun < 11:
            raise RuntimeError("The native Lab suite failed or was incomplete.")
        return
    with serve(None, args.port) as server:
        print(
            f"Open http://127.0.0.1:{server.server_port}/   Ctrl+C to stop.", flush=True
        )
        server.serve_forever()


def build(*selector):
    """Ask Cargo for the host artifact, respecting its configured target directory."""
    command = [
        "cargo",
        "build",
        "--release",
        "--locked",
        "--no-default-features",
        "--message-format=json-render-diagnostics",
        *selector,
    ]
    result = subprocess.run(command, stdout=subprocess.PIPE, text=True, check=True)
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if record["reason"] != "compiler-artifact":
            continue
        if selector == ("--lib",) and record["target"]["name"] == "rheon":
            for path in record["filenames"]:
                if path.endswith(".rlib"):
                    return Path(path).resolve(strict=True)
        if record["target"]["name"] == "voxel_live" and record["executable"]:
            return Path(record["executable"]).resolve(strict=True)
    raise RuntimeError(f"Cargo did not publish {selector!r}.")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def recorders(lab, dest):
    """Prepare an independent set of native recorders without creating any bank."""
    stage(lab, dest, RECORDERS.values(), ("lab-interface.patch",))
    library = build("--lib")
    dependencies = library.parent
    if dependencies.name != "deps":
        dependencies = dependencies / "deps"
    products = {}
    for name, source in RECORDERS.items():
        binary = dest / f"capture-{name}"
        subprocess.run(
            [
                "rustc",
                "--edition=2024",
                "-C",
                "opt-level=3",
                "--extern",
                f"rheon={library}",
                "-L",
                f"dependency={dependencies}",
                dest / source,
                "-o",
                binary,
            ],
            check=True,
        )
        products[name] = {
            "file": binary.name,
            "sha256": digest(binary),
            "source": source,
            "original_sha256": digest(lab / source),
            "patched_sha256": digest(dest / source),
        }
    manifest = {
        "format": "rheon-lab-recorders-v1",
        "phase_scheme": "GeometricTank::with_interface_substeps",
        "library_sha256": digest(library),
        "patch_sha256": digest(HERE / "lab-interface.patch"),
        "rustc": subprocess.check_output(["rustc", "-Vv"], text=True).strip(),
        "recorders": products,
    }
    (dest / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    print(
        f"Built four independent PLIC recorders and manifest.json in {dest}", flush=True
    )


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        allow_abbrev=False,
        epilog="The preview builds voxel_live unless RHEON_VOXEL_LIVE names an absolute executable.",
    )
    parser.add_argument(
        "--lab",
        type=Path,
        default=Path("../rheon-surrogate-lab"),
        help="trusted Lab source checkout (default ../rheon-surrogate-lab)",
    )
    parser.add_argument(
        "--keep", action="store_true", help="keep the preview copy on exit"
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--port", type=int, default=0, help="loopback port (0 picks a free port)"
    )
    mode.add_argument(
        "--check", action="store_true", help="run the native preview tests and exit"
    )
    mode.add_argument(
        "--recorders",
        action="store_true",
        help="build the four offline PLIC recorders in a new directory and exit",
    )
    mode.add_argument(
        "--qualify",
        choices=("interactions", "breadth", "all"),
        help="build the PLIC recorders, run the selected small Lab checks and keep the results",
    )
    args = parser.parse_args()
    if not 0 <= args.port <= 65535:
        parser.error("Expected a port from 0 to 65535.")
    if not Path("examples/voxel_live.rs").is_file():
        parser.error("Start this command from the Rheon repository root.")
    lab = args.lab.resolve(strict=True)
    scratch = Path.cwd() / ".generated"
    if scratch.is_symlink() or scratch.is_relative_to(lab):
        parser.error("Expected an independent Rheon .generated directory.")
    scratch.mkdir(exist_ok=True)
    prefix = "lab-recorders-" if args.recorders or args.qualify else "lab-preview-"
    dest = Path(tempfile.mkdtemp(prefix=prefix, dir=scratch))
    retain = False
    try:
        if args.recorders or args.qualify:
            if args.qualify:
                stage(lab, dest, CHECKS, ())
            recorders(lab, dest)
            retain = True
            if args.qualify:
                subprocess.run(
                    [sys.executable, "-IB", HERE / "qualification.py", args.qualify],
                    cwd=dest,
                    check=True,
                )
                print(f"Checks completed. See {dest / 'qualification.json'}")
            return
        stage(lab, dest, FILES, ("lab-live.patch", "preview.patch"))
        worker = (
            Path(os.environ["RHEON_VOXEL_LIVE"])
            if "RHEON_VOXEL_LIVE" in os.environ
            else build("--example", "voxel_live")
        )
        if not (
            worker.is_absolute() and worker.is_file() and os.access(worker, os.X_OK)
        ):
            parser.error("Set RHEON_VOXEL_LIVE to an absolute executable path.")
        os.environ["RHEON_VOXEL_LIVE"] = str(worker)
        print(
            f"Local preview with {worker}\nThe Lab's pinned results stay separate.",
            flush=True,
        )
        if args.keep:
            print(f"Keeping preview files in {dest}", flush=True)
            retain = True
        sys.path.insert(0, str(dest))
        run(args)
    finally:
        if not retain:
            shutil.rmtree(dest)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(130)
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
    except (OSError, ValueError, RuntimeError, ImportError) as error:
        sys.exit(f"Lab adapter unavailable. {error}")
