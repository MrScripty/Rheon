# Rheon examples

Run these commands from the repository root with the Rust toolchain in
`rust-toolchain.toml`.

## Flow around a bracket

Run five steps of a water collapse on a 32³ grid with CPU multigrid.

```sh
cargo run --locked --release --example voxel_cut_cell -- cpu-mg 32 5 collapse examples/scenes/cut-bracket.obj
```

See the [cut-cell example](voxel_cut_cell.rs) and [bracket mesh](scenes/cut-bracket.obj).

## Pressure on a 128³ grid

```sh
cargo run --locked --release --features parallel --example solve_speed_lab -- voxel-mg 128 6 3 obstacle
```

The [speed comparison](solve_speed_lab.rs) measures solver performance.
For a physical study, see the [wall refinement example](voxel_wall_refinement.rs)
and [graded step example](voxel_graded_backstep.rs).
