# Live Rheon 3D preview

From the Rheon root on Linux, use Git, the adjacent `../rheon-surrogate-lab`
checkout and its Python 3.12 environment. The launcher builds the worker unless you specify its absolute path.
The preview needs the local Lab playground files, including
`voxel-interface.mjs` and `test_rheon_live.py`.

```sh
RHEON_VOXEL_LIVE="$PWD/target/release/examples/voxel_live" ../rheon-surrogate-lab/.venv/bin/python -IB tools/lab-overlay/run.py
```

Open the printed loopback URL. The paddle starts at **24 × 9 × 24**.
The launcher verifies **Rheon · solid blade PLIC** and **60.05 L** before
serving. Choose **Scene** to try a piston or dam break. Press Ctrl+C in the
terminal to stop. Use `--port 8095` for a fixed port, or `--check` to run
the native HTTP and worker tests and exit.

This preview uses the supplied executable and a fresh copy of selected
Lab sources under Rheon's `.generated/`. Use `--lab PATH` to select another
trusted Lab checkout. An incompatible worker or source patch stops startup.
The preview leaves the Lab's pinned solver revision, records, datasets and
checkpoints untouched. Forces and torques remain unvalidated.

## Offline recorders and verification

These commands also work with the clean Lab source at `5203eaa`.
Run either command from the Rheon root.

```sh
../rheon-surrogate-lab/.venv/bin/python -IB tools/lab-overlay/run.py --recorders
../rheon-surrogate-lab/.venv/bin/python -IB tools/lab-overlay/run.py --qualify all
```

Each command creates a new `.generated/lab-recorders-*` directory.
It contains `capture-interactions`, `capture-breadth`, `capture-drift`
and `capture-drain`, their source files and a manifest with hashes.
All four select `GeometricTank::with_interface_substeps`. To check just
one suite, replace `all` with `interactions` or `breadth`. Completed runs
have `qualification.json`, per-case checks and `*.interface.csv` with
the 1–99% mixed share available as mixed cells divided by fluid cells.
A small mixed share cannot establish correct interface position.

For a custom closed tank use
`capture-interactions mask NX NY NZ CELLS_PER_METRE INITIAL OUTPUT --liquid-f64`.
INITIAL contains an X-fast byte mask (one for solid) followed by X-fast
little-endian binary64 water fractions. Solid cells must be dry. Omit
the flag to supply binary water bytes instead. Use a new OUTPUT file.
The interaction blade is a translating rectangle. For a rotating mesh
with fixed inlet and outlet, use the
[moving bracket export](../../docs/implementation/voxel-geometric-transport.md#moving-mesh-and-open-flow).
Preserve the historical recordings and checkpoints separately.
