# Integration issues

The starting point has independent limits for GPU rows, desktop authoring,
recording size and convex rasterization. Verify each in its owning workflow.

## Findings

- Closed high-contrast cases exposed a pressure rounding floor. Changing
  the multigrid reference to the first lightest fluid cell fixed the
  affected CPU fixtures without changing acceptance. Existing Jacobi
  backends keep their reference and can still exhaust the iteration limit.
- HLLC was referenced by the paused branch but its module was absent.
  Implemented the opt-in mixture flux and tested shared fallback.
- The first full release desktop run crashed on a saved carrier with no
  force snapshot. The recorded stack entered force encoding with the
  empty-vector pointer. The desktop now binds an optional force snapshot
  once per track and reuses it for initial recording, integration and
  publication. Both optimized desktop suites pass including saved reruns.
- At 128² a sequence of antialiased rectangles left stripes in archived
  slices. A single mesh with coincident edges and physical aspect ratio
  removed the stripes. Verified on a reopened Xvfb run and a mesh test.

No open integration blockers. The measured limits above remain documented.
