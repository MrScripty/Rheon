# Rheon

Rheon is a 3D fluid simulator in development, written in Rust. Use the
desktop app to inspect the flow and replay a simulation frame by frame.
Use the library or headless examples to run controlled experiments and
generate training data for faster fluid solvers.

## How the projects work together

**Rheon** simulates a scene → [Surrogate Lab](https://github.com/MrScripty/rheon-surrogate-lab) tests faster ways to simulate it → [Tuldok](https://github.com/MrScripty/Tuldok) compares the results.

In a sealed tank of water, Rheon calculates the pressure needed to keep
the flow incompressible. The lab trains a model to predict
that pressure, then checks how much the flow changes when the model
makes repeated predictions. Tuldok plots the time each prediction takes
against its error.

You can [compare a trained model with Rheon's solver](docs/ai-pressure-comparison.md)
in the desktop app. Both runs start from the same state and experience
the same forces. Watching them side by side reveals how a small error
in pressure can change the motion of the water over time.

![Rheon's native fluid laboratory with material controls, 3D view and timeline](docs/native-app-review/material-preview-a552d0a/material-accepted-orbit.jpg)

## Run the desktop

Install Rust through rustup; the repository selects Rust 1.92.0. From the repository root, with a working desktop graphics environment:

```sh
cargo run --locked --release --features desktop --bin rheon-desktop
```

Choose a scene and select **Simulate**. Orbit with left/middle drag, pan with Shift+drag, and zoom with Ctrl+drag or the wheel. Scrub accepted steps while calculation continues.

The desktop includes material controls, particle inspection, bounded obstacle and transport labs, and VTK export. See the [desktop guide](src/bin/desktop/README.md).

For a headless smoke run with PNG guidance output:

```sh
cargo run --locked --release --bin rheon -- --output rheon-demo
```

Use a new output directory. [Solver selection and threading](docs/COMPARISON.md) cover Jacobi/SGS comparisons and parallel runs.

## Explore the implementation

- Fixed-box carrier simulation with two pressure implementations
- Liquid/gas particle preview with physical units and static-mesh collision
- Conservative liquid-volume transport, forces and separately scoped boundary/obstacle operators
- A reusable Rust library, research book and worked examples

These components have different physical scopes. The particle preview is approximate; general coupled 3D flow, calibrated boundaries and broader physical validation remain development work.

## Documentation

[Examples](examples/) · [Material model](docs/material-fluids.md) · [Collision meshes](docs/collision-meshes.md) · [Research book](docs/research-book/README.md) · [Roadmap](docs/research-book/implementation/requirements-roadmap.md) · [Implementation reference](docs/implementation-reference.md) · [Screenshot details](docs/native-app-review/material-preview-a552d0a/README.md)

Licensed under [Apache-2.0](LICENSE).

