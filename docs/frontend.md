# Frontend Targets

Rheon will provide two GUI frontends with identical appearance and behavior:

- A Rust frontend using Bevy 0.18.
- A Godot frontend using Godot 4.6.

The two frontends should present the same workflows, controls, scene model,
presets, preview behavior, and export behavior. Engine choice should not change
the user-facing application.

## Parity Contract

Both frontends should consume the same simulation contracts instead of defining
engine-specific behavior. Differences between Bevy and Godot should be isolated
to rendering, input plumbing, windowing, and engine integration code.

Parity should be evaluated across:

- Layout and visual styling.
- Scene editing controls.
- Simulation playback controls.
- Camera and viewport behavior.
- Viewport-to-backend simulation budget feedback.
- Preset loading and saving.
- Guidance-pass export behavior.
- Error and validation states.
- Deterministic scene playback for the same seed and settings.

## Architecture Implications

The shared simulation model should live outside both GUI implementations. The
frontends should be thin hosts over shared scene, simulation, and export
contracts.

The likely split is:

- Shared simulation and scene contracts.
- Bevy-specific GUI host.
- Godot-specific GUI host.
- Shared visual specification for layout, controls, colors, labels, and states.
- Shared examples and fixtures used to compare frontend behavior.

## Viewport Budget Feedback

Both frontends should provide the backend with equivalent render-budget hints
when simulation density should be tied to final screen-space visibility.

Minimum shared feedback:

- Viewport width and height in pixels.
- Normalized visible screen-space fraction covered by the fluid.
- Target samples per visible pixel.
- Minimum and maximum sample count.
- Minimum world-space density floor.
- Off-camera simulation policy.
- Current camera transform and projection when available.

For animated cameras or moving simulations, frontends should also provide
lookahead data when the camera path is known. This lets the backend refine
before a close-up arrives instead of reacting after the frame already needs more
detail.

Bevy and Godot should compute these values from the same rules so a scene does
not receive different simulation density only because it is hosted by a
different engine.

The default off-camera policy should keep a coarse persistent simulation state.
Frontend visibility feedback should increase or decrease detail; it should not
silently delete fluid that may become visible after a camera move.

## Local Godot Runtime

For this workspace, Godot 4.6 Mono is available at:

`/media/jeremy/OrangeCream/Linux Software/apps/extracted/Godot_v4.6-stable_mono_linux_x86_64/`
