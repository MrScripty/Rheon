# Accepted-publication recording, version 1

The native `rheon::recording` API retains numerical publications after their producer
ends. `StepRecorder` commits one `RecordedStep` with its fields in one SQLite
transaction. `RecordingReader::select(ordinal)` and `select_generation(generation)`
read the exact indexed publication. Missing or corrupt records return an error.
Neither API consults the current simulation or substitutes a newer publication.
`verify()` checks the entire committed sequence in one read transaction using one bounded step at a time. Pause the producer for long audits: its commits can otherwise reach the bounded SQLite busy timeout.
This is inspection/interchange data, **not a restartable integrator checkpoint**.

The integrated desktop producers are the existing material/SPH preview (including
accepted collision response) and the fixed sealed-box native carrier using either
Jacobi PCG v1 or symmetric Gauss-Seidel PCG v1. Coverage is the exact inventory below,
not all numerical fields in all Rheon solvers. Other session/lab/provider/surface/
volume/viscosity/browser producers are not connected. The generic named-field archive
also accepts native f32/f64/u64/u8 fields from independent hosts.

Canonical storage is **SQLite with indexed metadata and contiguous binary field
BLOBs, one row per field per step**; no per-cell SQL rows, compression or quantization.
CSV is an explicit sample/particle export. Selection loads and hashes a complete
bounded publication; efficient spatial subsets/field-only verified reads/time-series
scans are not implemented. Append is synchronous FULL/DELETE-journal I/O. See the
[measured storage decision](../plans/recorded-carrier-inspection/reports/storage-decision.md)
for32³/64³ file size, latency, process RSS and host/cache qualification.

## Material field authority

`material_publication` reads `ParticleFluidSimulation`'s canonical accepted slices;
`material_snapshot_publication` reads the existing immutable `MaterialSnapshot`.
The adapters never recompute density, pressure, acceleration or particle state.

| Field | Representation / units | Association / timing |
|---|---|---|
| position | binary64 XYZ, m | append-only particle index within run; accepted publication |
| velocity | binary64 XYZ, m/s | same index; accepted publication |
| mass | binary64, kg | same index; accepted publication |
| temperature | binary64, K | same index; accepted publication |
| material | u8, 0 emitted / 1 surrounding | same index; accepted publication |
| density | binary64, kg/m³ | same index; post-emission/pre-integration evaluation |
| pressure | binary64, Pa | same evaluation; liquid positive compression / gas absolute EOS; no common gauge |
| acceleration | binary64 XYZ, m/s² | same evaluation; gravity/pair forces; excludes subsequent wall response |

`RecordedStep.time` is simulated publication time, `dt` is the actual accepted
increment, and each diagnostic field stores its earlier simulated evaluation time.
These are not wall-clock timestamps. Constructor generation zero has no `dt` or
diagnostic fields. The canonical material decoder rejects constructor diagnostics and accepted material
publications missing any diagnostic; generic named-field records may remain sparse.
Missing fields remain absent. Evaluation positions, individual
pair forces, wall impulses, solver scratch and complete emission/integrator state
are not retained. Inspector force is explicitly **derived** mass × acceleration;
its totals are derived raw totals, not conservation residuals.

The archive binds run ID, caller-declared source revision, solver/API/control
version identity, actual grid counts/origin/spacing, opaque exact Rust Debug
configuration/control/report text and caller-declared build/provenance text.
Rust's finite float Debug representation preserves numeric values, but this text is
opaque provenance, not a stable executable configuration codec. Optional collision
geometry has a content SHA256 of vertex bits and triangle indices, policy and
counts; mesh source bytes are not embedded. Inspection and existing VTK export need
no mesh lookup. Desktop source/build/toolchain identities are explicitly unspecified
unless supplied by an external host; process-local run ID is not globally unique.
No reproducibility or authenticity claim follows from a declared revision/hash.

## Fixed-box carrier field authority

`carrier_run` binds actual Simulation config/grid/method; `carrier_publication` borrows
accepted state and a success-stamped interval pressure view. Admitted methods are
`Simulation::step` (optional SmokeSource) and `step_with_emitter`, with both current
PressureImplementation variants. Actual requested dt, source/emitter inputs, accepted
report and actual previous-time bits are copied only after acceptance. No array or
physics algorithm/allocation inventory changes; the extra stamp is small metadata.

| Field | Native bits / units | Association / stage |
|---|---|---|
|velocity_x|f32, m/s|(Nx+1,Ny,Nz), offset(0,½,½), x-fast; constructor/accepted|
|velocity_y|f32, m/s|(Nx,Ny+1,Nz), offset(½,0,½); constructor/accepted|
|velocity_z|f32, m/s|(Nx,Ny,Nz+1), offset(½,½,0); constructor/accepted|
|tracer|f32, dimensionless1|(Nx,Ny,Nz), offset(½,½,½); appearance concentration[0,1]|
|interval_pressure|f64, Pa|same cell centers; accepted projection interval; cell0 gauge=0|

Lab Cartesian XYZ positions are origin+(indices+offset)×spacing in m. Constructor
has exactly 4 fields and no pressure. Accepted has exactly 5, with publication time/dt;
pressure evaluation_time means **actual interval start**, interval end is publication
time, and stage explicitly identifies interval projection pressure. It is not endpoint,
absolute/free-surface pressure or temperature/buoyancy. Actual controls/report Debug
text remains opaque provenance. The decoder binds all dimensions to recorded geometry,
checks inventory/types/units/associations/stages/tracer range/pressure gauge/interval.

Any later prepare/reset/commit attempt invalidates pressure inspection, including a
rejected/cancelled attempt which preserves accepted velocity/tracer. Capture immediately
after an admitted success, before another attempt. Generation>0 without a success
stamp is refused, never emitted as partial canonical carrier state. Other Simulation
APIs do not receive this stamp. Reset increments generation while zeroing time; create
a fresh Simulation and run instead of treating reset as constructor zero. Rejected
candidates add no recording; gaps/duplicate acceptance remain refused by StepRecorder.
Pressure residuals/Krylov scratch, masks/fraction, other domains/backends, complete
emitter/integrator state and restart capability are not retained.

## Desktop live and cold selection

Every accepted material/carrier step commits before its matching appearance preview.
Carrier comparisons use independent archives/readers/identities, caps **per track**;
changing active track does not overwrite another track's selected data. Settings expose
directory/database/record caps and keep-all/stop policy for both modes. 64³ full-pressure
1025 records require about6.05 GiB raw and do not fit the default 1 GiB database cap.
A configured run may stop at capacity; no automatic downsampling, eviction or loss
of numerical precision is used to fit it.

Open numerical archive→local SQLite path→Open recorded run is available when no
worker is active. Uses the displayed recording import caps (maximum 10001 publications),
starts at recorded ordinal 0, and supports previous/next/slider selection, raw named-field
sample inspection/CSV, canonical material VTP or carrier VTI export, and explicit full
integrity audit. Unknown generic solvers expose their actual named fields/sample CSV;
no canonical material/carrier export is fabricated. Field selection persists **by name**;
absent fields/indices stay unavailable. Typed scalar values use round-trip Display;
CSV includes exact selected generation/publication/evaluation times, units, association,
stage/type/dimensions/components. Particle IDs remain run-scoped append-only indices.

Cold opening uses archive geometry/provenance and no live simulation. It provides
numerical inspection, not a reconstructed appearance scene/emitter/collision mesh.
Back to simulation explicitly returns to the retained live timeline. Failed open,
explicit selection, count/status read or audit clears raw/decoded caches and export
controls; same-ordinal explicit selection revalidates. Repainting alone reuses the
owned previously verified publication until selection/reload/audit changes it; it does
not continuously poll externally modified bytes. Opening quick_check and full audit
are synchronous; audit may block a producer, so pause it first. Native-window graphics
remain unqualified in the display-less environment; headless egui controls are tested.

## Publication, failure and retention

Use one `StepRecorder` on a fresh caller-owned local path. Existing files are refused.
The caller must protect the path and its ancestors from concurrent replacement.
Untrusted/shared directory mutation and network filesystems are outside this slice.
No symlink archive import, writer resume, multiwriter operation, migration, eviction,
background writer, automatic expiry or deletion is supported. SQLite's local
filesystem locking/flush assumptions apply. The adapter uses DELETE rollback
journals and FULL synchronous commits; it never deletes a hot journal as recovery.
See [SQLite atomic commit](https://www.sqlite.org/atomiccommit.html).

Append only after numerical acceptance. Rejected steps, stability retries and
cancelled candidates do not acquire an ordinal. Adjacent committed generations and
actual increments are checked; gaps are rejected. The first record may be constructor
zero or accepted generation one; beginning after earlier accepted steps is refused.
The desktop commits each accepted step before publishing its matching visual preview.
Cancellation during physics publishes nothing; cancellation after acceptance allows
that step's synchronous recording to finish before terminal cancellation. Recording
is not preemptible and has no hard realtime promise.

A recording error stops the worker. It cannot undo an already accepted numerical
step. The terminal status reports the last accepted generation and the recorded
prefix, including a possible unrecorded accepted tail. Append errors poison further
append admission so an uncertain commit is never retried on guessed state. `recorded_count()` is acknowledged commits, not proof of a failed append’s outcome. A fresh
reader determines which transactions committed. A terminal attempt closes append admission before reconciliation or writing and
cannot be retried on the same writer. Terminal-status failure has an uncertain
outcome, is itself reported, and requires fresh-reader reconciliation; an `active`
status on that reader means unknown/incomplete. `active` on cold reopen means incomplete:
a crash may have occurred between numerical acceptance and recording. Do not infer
that every accepted step was recorded merely because the last indexed step is valid.
No destructor marks a dropped run complete. SQLite rolls back an interrupted partial
transaction on reopen; committed-prefix integrity is checked independently.

`finish("completed", ..., Some(last_generation))` requires the supplied accepted
tail to match the writer's acknowledged committed tail and requires an unpoisoned
writer. `failed` and `cancelled` may declare an unrecorded tail, but every terminal
declaration must cover the durable recorded generation; a lower or absent declared
tail is rejected when records exist and is independently rejected by full audit. An explicit successful finish and complete `verify()` are needed
for a completed-archive claim. Error classification preserves I/O/SQLite causes,
invalid input, unsupported version/type, limit, missing selection and integrity.
SHA256 detects accidental metadata/data modification; it does not authenticate an
archive against an author who can replace both values and hashes.

## Resource settings

`RecordingLimits` stores `max_database_bytes`, `max_record_bytes`, `max_records`.
Retention is `keep_all_stop`: committed steps remain until explicitly removed by
the owner. Record quota includes the constructor when supplied. The desktop exposes
directory, database cap and record cap; its record quota is requested steps + one.
Reset/new run uses a fresh filename and preserves earlier files on disk.

The database cap is floored to 4096-byte pages and enforced using SQLite
[`max_page_count`](https://www.sqlite.org/pragma.html#pragma_max_page_count).
At least 64 KiB is required. FULL returns an error and rolls back the step. The
main database cap excludes the active rollback journal, filesystem metadata and
page/sector overhead. A transaction may temporarily require roughly one additional
database's worth of journal space; budget approximately twice the database cap plus
filesystem overhead. This is an explicit database-size limit, not a hard total-volume
quota. There is no unbounded WAL, history queue or frame index in memory.

The per-record limit caps field blobs plus field/control text, checked before
material encoding; the material adapter conservatively includes 2048 descriptor
bytes. The default is 64 MiB per record. It accepts at most 128 MiB per record, 32 fields, 16 components per field and
16 KiB per metadata text. Selected readers preflight summed blob/text size before
allocating field data; SQLite also has a row-length limit (record cap + 64 KiB
metadata margin), a 1 MiB page-cache target per connection, no mmap and file-backed
temporary storage. Cache targets are not hard allocator caps. One encoded record, one raw and one decoded selected publication per supported
comparison track (desktop admits at most two distinct pressure methods), the retained
cold inspector, bounded glyph cache, SQLite copies, allocator/connection overhead and
the live simulation may coexist. Returning from cold inspection may retain its selected
raw/decoded publication until another archive replaces it. Payload limits are per
publication/connection, not the sum of these bounded caches. Caller-owned
archives/Vecs are outside this limit. Memory does not grow with recorded step count
unless the caller deliberately retains returned steps. No whole-process/RSS,
performance, power-loss-on-faulty-storage or hostile-file parsing cap is claimed.

## Runnable CPU example and separate-process reload

Use the pinned Rust 1.99.1 toolchain, a fresh owned directory, and actual source identity:

```sh
mkdir -p .generated/recording-demo
cargo run --locked --no-default-features --example recorded_material -- \
  record .generated/recording-demo/run.sqlite SOURCE_REVISION
cargo run --locked --no-default-features --example recorded_material -- \
  inspect .generated/recording-demo/run.sqlite 1 .generated/recording-demo/step-1.vtp
```

The record process writes constructor + five accepted CPU steps. The inspect process
verifies and selects ordinal one after the producer has exited, then calls the
existing `write_particles_vtp` contract. `.vtp` bytes and CSV in the inspector use
selected publication/evaluation times. CSV includes run ID and particle ID; an ID
absent at an older step stays absent rather than selecting a different particle. Desktop selection does not change when the
worker records another step; Follow live explicitly selects the matching latest
preview. The cold desktop view and public API/examples provide indexed reload and
selected export after the producer exits.

## Generic SQLite consumer contract

Version is `PRAGMA user_version = 1`; unknown versions/types/stages are rejected.
No old archive version exists and no migration/deletion fallback is supplied.
The schema is owned by `src/recording.rs`; all authoritative tables are:

- `run`: sole id=1 header, actual provenance/geometry, limits, retention and digest.
- `lifecycle`: sole id=1, active/completed/cancelled/failed, detail, optional accepted
  generation and digest. It is independent of step atomicity.
- `steps`: indexed integer ordinal, unique generation BLOB, time/dt BLOB, stage
  (0 constructor / 1 accepted), controls, field count, payload bytes and digest.
- `fields`: (ordinal, field_index) primary key, unique names per step, units,
  association, stage, optional evaluation-time BLOB, dimensions, components,
  scalar_type and data BLOB. No omitted-field placeholder rows.

U64 counters and f64 times are eight little-endian bytes, preserving full u64
range and IEEE754 bits. Geometry is three u64 counts + three f64 spacings + three
f64 origins (72 bytes). Dimensions are three LE u64 values (24 bytes). Field data
is LE IEEE754 f64/f32 or LE u64/u8; tuples are x-fast and components are interleaved.
Dimensions × components × scalar width must equal blob length with checked
arithmetic. Zero tuples are supported. Floating fields must be finite. Association
strings identify sampling layout; generic producers must supply physical stage,
units and associations rather than deriving them from names.

Hash framing is LE u64 byte-length prefixes for every text and field-data length,
explicit presence u8 + LE bits for optional times. Run SHA256 covers run_id,
revision/solver/configuration/provenance in that order, geometry, three limits and
retention. Step SHA256 covers run digest, ordinal, generation, time, optional dt,
u8 stage, controls, field count, then each field in index order: name/units/
association/stage/scalar_type, optional evaluation time, dimensions, components,
blob length and blob. Lifecycle SHA256 covers run digest, outcome/detail, optional
generation presence + LE u64. Integrity is always checked on Rust selection;
external consumers must implement these checks or call the Rust reader first.

A direct independent consumer can enumerate names and inspect exact bits without
Rheon-specific rendering code (this small snippet assumes a previously verified file):

```python
import sqlite3, struct
with sqlite3.connect(".generated/recording-demo/run.sqlite") as db:
    assert db.execute("PRAGMA user_version").fetchone()[0] == 1
    time_bits = db.execute("SELECT time FROM steps WHERE ordinal=1").fetchone()[0]
    print("selected publication seconds", struct.unpack("<d", time_bits)[0])
    for name, kind, units, association, data in db.execute(
        "SELECT name,scalar_type,units,association,data FROM fields "
        "WHERE ordinal=1 ORDER BY field_index"
    ):
        print(name, kind, units, association, len(data))
```

The legacy `MaterialSnapshot`, session dense3D and VTK formats remain independently
versioned. This archive is not a completed dense3D dataset or a replacement VTK format.

The small carrier CPU example records a non-cubic grid, constructor plus three
accepted smoke-source steps. In separate processes:

```sh
cargo run --locked --no-default-features --example recorded_carrier -- \
  record NEW.sqlite SOURCE_REVISION
cargo run --locked --no-default-features --example recorded_carrier -- \
  inspect RUN.sqlite 1 NEW.vti
```

Every named field is inventoried, the full committed prefix is audited, ordinal 1 is
selected exactly, and carrier VTI retains native face/tracer/pressure precision and
interval associations without inventing represented volume.


## Water/Air solver recordings

The sealed Water/Air solver identifier retains its `RVM1:` configuration.
Runs with one or more periodic face pairs declare
`rheon-voxel-two-material-mac-v2/matched-donor-strain-jacobi-v1` and use
`RVM2:`. Its hex configuration appends one byte to the 128-byte sealed
configuration. Bits 0, 1 and 2 indicate X, Y and Z periodic pairs. The
reader rejects an empty mask, unknown bits, and an inconsistent pair of
stored seam velocities. The existing field names, units, x-fast dimensions
and interval pressure convention apply to both profiles.

Periodic desktop inputs use frozen-input version 4 and capture the three
axes in the digested walls declaration. Version 3 continues to read closed
free-slip walls. Cold run-set binding compares the saved axes to the
recording header before selecting any fields.

Surface-tension runs declare
`rheon-voxel-two-material-mac-v3/matched-donor-strain-jacobi-csf-v1`
and use `RVM3:`. This configuration keeps the 129-byte layout with the axis
mask, then appends the positive finite surface tension in N/m as one
little-endian binary64 value. A zero axis mask is valid for this profile
and represents free-slip walls on every face. The frozen desktop input
uses version 5 with a required `surface_tension_n_m` value in the digested
payload. Cold binding compares its exact bits with the archive header.

Runs with one or more prescribed wall contact angles declare
`rheon-voxel-two-material-mac-v4/matched-donor-strain-jacobi-csf-wetting-v1`
and use `RVM4:`. The hex configuration appends six little-endian binary64
values in `[X−, X+, Y−, Y+, Z−, Z+]` order to the 137-byte `RVM3:` layout.
Positive zero encodes an unspecified angle. Each specified degree value is
subject to the solid-wall and positive-tension requirements, and the reader
requires at least one specified face. Frozen desktop input version 6 includes
`wall_contact_angles_deg` as three low/high pairs with `null` for unspecified
faces. Cold binding verifies all six against the recording header.

Heat-transfer runs declare
`rheon-voxel-two-material-mac-v5/matched-donor-strain-jacobi-thermal-v1`
and use `RVM5:`. They use the same 185-byte prefix layout as `RVM4:` and append
ten little-endian binary64 values. The first four are the liquid and gas
specific heats in J/(kg·K), then the liquid and gas conductivities in W/(m·K).
The final six are optional fixed wall temperatures in kelvin in the same
face order as the contact angles. Positive zero encodes an insulated face
in the wall slots. Thermal runs may specify zero surface tension and omit
all wall angles. A periodic face cannot specify a fixed temperature.

Each constructor and accepted endpoint carries one additional cell field,
`temperature`, in kelvin, stored as x-fast binary64 values. The reader
verifies its inventory, shape, physical range and endpoint stage. The
desktop's frozen input version 7 captures the coefficients and wall settings
plus the initial temperature for each of the two authored materials under
`thermal`. Cold binding checks the header and all constructor temperatures
against the digested original input.

Fixed-solid runs declare
`rheon-voxel-two-material-mac-v6/matched-donor-strain-jacobi-solid-box-v1`
and use `RVM6:`. They append six unsigned bytes to the 265-byte `RVM5:` layout
in lower XYZ then upper XYZ order. These are grid plane indices. All-zero
thermal bytes in `RVM6:` indicate that thermal evolution is disabled.
The solid cells store zero fraction and pressure and, when enabled, zero
temperature as an occupancy sentinel. All faces touching the solid have
zero normal speed. The geometry disambiguates these slots from the fluid
portion of the lattice.

Accepted intervals add `solid_force` in N and `solid_torque` in `N*m`. Each
holds six binary64 values in `[3,2,1]` shape for XYZ pressure then XYZ
viscous shear. The stage is `accepted_interval_solid_load`, and the evaluation
time associates the load with the interval start. Torque is about the stored
box's geometric center. Frozen input version 8 binds `solid_box_planes`
with the existing initial-material distribution; its plane indices replace
the mesh source dependency. The cold reader checks geometry, zero solid
slots, and the load inventory before exposing the fields.

Open-face runs declare
`rheon-voxel-two-material-mac-v7/matched-donor-strain-jacobi-open-faces-v1`
and use `RVM7:`. They append six 25-byte records to the 271-byte `RVM6:`
layout in X−, X+, Y−, Y+, Z−, Z+ order. Each record contains one tag and three
little-endian binary64 values. The tag is zero for an unassigned face, one
for an inward velocity inlet, and two for a prescribed pressure face. The
three values are speed in m/s or pressure in Pa, incoming liquid fraction,
and incoming temperature in kelvin. An unassigned face uses 25 zero bytes.
Six zero box indices mean the scene has no box.

Accepted intervals with open faces include `open_phase_volume` in m³ with
shape `[2,2,6]`, `open_momentum` in kg·m/s with shape `[3,2,6]`, and, for a
thermal run, `open_sensible_energy` in J with shape `[1,2,6]`. Values are
binary64 with components fastest, then incoming/outgoing, then face in the
order above. The components are liquid and gas for volume or world XYZ for
momentum. The evaluation time points to the interval start. The reader checks
boundary speeds and stored divergence, and the prescribed face pressures
provide the projection's pressure reference. Frozen input version 9 binds
the six face settings and indicates whether the initial velocities are zero
or projected from velocity inlets.

All current profiles assume constant inlet speeds and the original
viscous boundary condition at pressure openings. Both `voxel_material_run`
and `voxel_material_publication` return `RecordingError::Unsupported`
for [ramped inlets or developed pressure ends](../implementation/voxel-inlet-startup.md),
including both step-start and [interval-mean transport](../implementation/voxel-integrated-inlet.md)
even after the ramp reaches its target. The stored `open_momentum`
field describes advected momentum only. The optional `OpenMomentum`
step audit also includes forces, reactions and closure measurements.
That audit and the optional `CutWallLoad` samples are available to the
caller and have no recording fields.

Translating-solid runs declare
`rheon-voxel-two-material-mac-v8/matched-donor-strain-jacobi-translation-v1`
and use `RVM8:`. They append a 58-byte motion record to the 271-byte fixed
box layout. A one-byte tag selects prescribed translation (1) or free
translation (2). The next byte holds the free axes as an XYZ bitmask and
is zero for prescribed translation. Seven little-endian binary64 values
store initial Cartesian velocity, prescribed acceleration or applied force
in Cartesian order, and the mass in kg (zero for prescribed translation).
The geometry, periodic pairs, thermal properties, and fixed solid footprint
retain their previous encoding. Frozen input version 10 binds the box
motion and identifies projected body-frame startup for a nonzero initial
box speed.

Each frame includes `solid_translation` in m and `solid_velocity` in m/s as
XYZ vectors of shape `[3,1,1]`. They describe the endpoint in the laboratory
frame, with unwrapped translation. Staggered velocities are relative to
the box-attached grid. Accepted free-translation intervals additionally
carry `solid_fluid_impulse` in N·s and `translation_momentum_residual` in
kg·m/s with the same shape and the evaluation time of the interval start.
The decoder checks inactive axes, constructor pose, and the stored velocity
divergence. The pressure and viscous torque reference is the unwrapped
box center at the accepted endpoint.

Editable desktop drafts use schema version 2 when they carry scene settings.
The digest covers both the original contents document and the typed settings
for boundary faces, the box and its motion, capillarity, heat, gravity, and
the requested run intervals. The editor can save incomplete arrangements.
Solver admission runs when the user starts a run. Version 1 drafts continue
to decode as contents documents.

Two-liquid runs declare
`rheon-voxel-two-material-mac-v9/matched-donor-strain-jacobi-binary-liquids-v1`
and use `RVM9:`. The layout is 488 bytes. It uses the first 421 bytes of
`RVM7:` for materials, geometry-dependent settings, and optional open
faces, followed by the 58-byte `RVM8:` motion record. Zero tags and padding
represent absent open faces and fixed motion. The last nine bytes are
the liquid-pair mode tag and a little-endian binary64 coefficient. Tag
one denotes immiscible liquids and the coefficient bytes are zero. Tag
two denotes miscible liquids and the coefficient is the positive
diffusivity in m²/s. Two-liquid publications store
`component_a_volume_fraction` with the same cell shape and units as
`liquid_fraction`; liquid B occupies the complement in fluid cells.
Open-face constituent volumes use A/B order. Frozen input version 11
and editable draft version 3 capture the chosen model and both pure
liquids' density and viscosity.

Runs with CUDA Jacobi pressure and no later layout requirements declare
`rheon-voxel-two-material-mac-v10/matched-donor-strain-cuda-jacobi-pcg-v1`
and use `RVM10:`. The 488-byte layout matches `RVM9:` and adds mode tag
zero with a zero coefficient for liquid–gas scenes. The solver identifier
binds the pressure backend. The selected fields and their interpretation are
the same as for CPU. Readers need no CUDA toolkit or device. Frozen input
version 12 records `pressure_backend: "cuda"` as part of the recipe digest.
Earlier input versions retain their CPU interpretation. An explicit backend
switch creates a new recipe from the saved constructor state, and the new run
intent records the digest of its source manifest.

Voxelized solids use
`rheon-voxel-two-material-mac-v11/matched-donor-strain-solid-mask-v1`
and `RVM11:`. The first 488 bytes use the `RVM10:` layout with box
planes zeroed. The next byte records CPU (0) or CUDA pressure (1), followed
by the 32-byte SHA-256 digest of the packed occupancy. Each constructor
and accepted publication carries the packed bytes in the `u8`
`solid_occupancy` field. Bits are low-bit first in x-fast cell order,
with zero padding in the final byte. A reader can verify the geometry
from any selected interval and identify solid cells for slices and probes.
Draft version 4 and frozen input version 13 store the same bytes in
standard base64 under `solid_mask_base64`. Frozen input still binds the
full scene and its chosen pressure backend.

Scenes with no-slip exterior walls use
`rheon-voxel-two-material-mac-v12/matched-donor-strain-no-slip-walls-v1`
and `RVM12:`. The first 521 bytes follow the `RVM11:` layout. A shape
presence byte follows the optional shape digest. A zero presence byte
requires a zero digest. The last byte uses bits 0–5 for low and high faces
in X, Y, Z order. At least one of those bits is set, and only solid exterior
faces may be selected. Draft version 5 and frozen input version 14 carry
the ordered selections under `no_slip_walls`. Older voxel archives retain
the free-slip interpretation of their exterior walls.

Runs with limited linear momentum transport declare
`rheon-voxel-two-material-mac-v13/limited-linear-momentum-strain-v1` and
use `RVM13:`. Its 523 bytes follow the `RVM12:` layout and allow a zero
no-slip mask. The identifier binds the momentum scheme. The pressure
backend byte and geometry, phase, and interval fields keep their meanings.
Draft version 6 stores `momentum_transport: "limited_linear"`. Frozen
input version 15 records `limited_linear_momentum_strain_v1` as its
method. Prior profiles decode with donor-cell momentum transport.

Solid boxes spanning one periodic axis use
`rheon-voxel-two-material-mac-v14/periodic-spanning-box-v1` and
`RVM14:`. The first 523 bytes follow the `RVM13:` layout. The encoded
lower and upper box planes are both zero on the spanning axis. The reader
uses the grid count as its upper plane and requires a periodic pair there.
The solid mask presence and digest are zero. The final byte is zero for
donor-cell momentum or one for limited linear momentum. Frozen constructor
version 16 records the physical box planes, including the actual upper
plane, and binds the matched periodic pair.

Whole-cell multigrid PCG archives use a 525-byte layout. The reader requires
a matching solver identifier, prefix and backend byte at zero-based offset 488.

| Device | Solver identifier | Prefix | Backend byte | Frozen input | `pressure_backend` |
| --- | --- | --- | --- | --- | --- |
| CPU | `rheon-voxel-two-material-mac-v15/cpu-multigrid-pcg-v1` | `RVM15:` | 2 | 17 | `"multigrid"` |
| CUDA | `rheon-voxel-two-material-mac-v16/cuda-multigrid-pcg-v1` | `RVM16:` | 3 | 18 | `"cuda_multigrid"` |

The first 523 bytes follow `RVM13:` with the indicated backend byte.
The last two bytes flag limited linear momentum and a periodic spanning
box respectively. Each flag accepts zero or one.
Sealed runs use the pressure stage
`accepted_interval_projection; first minimum-density fluid cell gauge=0`.
The reader recomputes density from the recorded fraction and pure material
properties, excludes solid cells, and checks that the first minimum in
x-fast order has zero pressure. Open runs retain their prescribed-face
pressure stage. The reference can change between accepted intervals.

Both frozen constructors record `matched_donor_strain_multigrid_v1` or
`limited_linear_momentum_strain_v1`. The editable draft remains independent
of the solver choice. A CPU-only reader can inspect either archive and
use the frozen inputs for a new CPU rerun. Prior CPU and CUDA archives
and input versions retain their original tags and pressure references.
Older readers cannot interpret the new identifiers or larger budgets.

Voxel archive readers support 4–1000 cells per axis within the 128 MiB record
and 1280 MiB numerical payload ceilings. The ceilings usually bind first: they
admit elongated grids at 1000 cells but no cube near that size. Grid counts
use the same representation in the archive header.

The six solid box planes keep their single bytes in each layout, holding the
low eight bits. When any plane exceeds 255, the configuration ends with six
more bytes holding the high eight bits in the same order. A periodic span
remains a pair of zeros. The reader rejects a suffix that is entirely zero,
so each box has one encoding and archives with smaller planes are unchanged.
Earlier readers report an unsupported grid or an invalid configuration length.

### Fixed cut-cell solids

The profiles in this section specify full-cell wall traction. With
[experimental planar traction](../implementation/voxel-planar-traction.md)
enabled, both `voxel_material_run` and `voxel_material_publication` return
`RecordingError::Unsupported("planar wall traction")` because the
stored method would be ambiguous. With
[wall strips](../implementation/voxel-wall-strip-coupling.md) the
equivalent error is `RecordingError::Unsupported("wall strips")`.
The older profiles have no entry for the subdivision count or
per-column velocity history. When a time-dependent inlet is also
enabled, its recording restriction is checked first.

Donor and limited linear simulations from `new_with_cut_cells` and
`new_with_subcycled_cut_cells` use `rheon-voxel-two-material-mac-v17/conservative-cut-cells-v1` and
`RVM17:`, even if the solid covers no cell completely. The first 525
bytes follow the multigrid layout. Pressure backend byte 488 accepts
CPU (0), CUDA (1), CPU multigrid (2) or CUDA multigrid (3). Box, mask,
motion and surface tension settings must all be zero. Bytes 525–556
hold the SHA-256 digest of the exact mesh bytes. Byte 557 selects local
transport (bit 0), CUDA viscosity (bit 1) and CUDA momentum (bit 2).
CUDA momentum in RVM17 requires both other bits. Local transport requires
isothermal donor-cell momentum without relative diffusion.

Centered SSPRK3 uses separate identifiers with momentum code 2 at byte
523. The regular 525-byte layout uses `RVM18:` and
`rheon-voxel-two-material-mac-v18/centered-ssprk3-v1`. The cut layout uses
`RVM19:` and `rheon-voxel-two-material-mac-v19/centered-ssprk3-cut-cells-v1`.
Both accept pressure codes 0–3 and use editable draft version 8. RVM19
requires local transport off. Bit 2 requires bit 1, giving flag value 6
for combined GPU momentum and viscosity. Frozen input version 20
(`centered_ssprk3_v1`) preserves host transport even for a previous
CUDA pressure run. New CUDA cut runs use version 22
(`cuda_centered_ssprk3_v1`). A change to CPU pressure reselects host
transport. The shear marker is recomputed on rerun. Optional quadratic
wall fits are endpoint diagnostics outside the archive.

Whole-cell incremental pressure uses `RVM20:` and
`rheon-voxel-two-material-mac-v20/incremental-pressure-ssprk3-v1`,
the 525-byte regular layout with momentum code 3 at byte 523, and
pressure codes 0–3. It requires fixed, whole-cell geometry with closed
or periodic boundaries. The interval field contains the accumulated
pressure in the current gauge. The desktop uses draft version 9 and
frozen input version 21 (`incremental_pressure_ssprk3_v1`). Readers
reject mismatched solver codes, prefixes and geometry.

Incremental pressure on a fixed cut mesh uses `RVM21:` and
`rheon-voxel-two-material-mac-v21/incremental-pressure-ssprk3-cut-cells-v1`.
It uses the 558-byte cut layout and momentum code 3 at byte 523.
Closed and periodic faces are supported. Local substeps are excluded.
As in RVM19 the CUDA momentum bit also requires the viscosity bit.
The recorded field contains accumulated pressure. The desktop uses
draft 10 and frozen input 23. The backend selects host or CUDA bulk
updates. The header also stores the actual execution flags for library
runs that request CUDA pressure without bulk updates.

Geometric interface substeps use `RVM22:` for full cells and
`RVM23:` for fixed cut geometry. The headers are 525 and 558 bytes
respectively. Byte 523 is transport code 4. The three-byte
`interface_transport` or `cut_transport` field stores that code in bits
5–7 of the first byte. The remaining bytes give the phase count and
maximum local momentum count. Both are zero at construction. An accepted
step has one phase update and 1–64 momentum updates. The desktop uses
drafts 11 and 12 with frozen inputs 24 and 25. Moving world-grid cut
topology uses a separate [field export](../implementation/voxel-geometric-transport.md#moving-mesh-and-open-flow).

Every cut constructor and accepted snapshot carries three additional fields.

| Field | Storage | Contents |
| --- | --- | --- |
| `cut_mesh` | `u8` | Complete mesh in the RCM1 format below. |
| `cut_transport` | 3 × `u8` | Operator flags from byte 557, with the pressure code in bits 3–4 and transport in bits 5–7 (0 donor, 1 limited, 2 centered for RVM19, 3 incremental for RVM21, 4 geometric for RVM23). The next two bytes give phase and momentum update counts. Both are zero at construction, then one for ordinary transport or 1–8 for local transport. RVM23 uses the counts above. |
| `phase_mass` | 2 × `f64`, kg | Masses of A and B from the recorded fractions, constituent densities and fluid volumes. |

`voxel_cut_mesh_bytes` emits the four ASCII bytes `RCM1`, a policy byte
(1 for convex, 2 for a two-sided source), then vertex and triangle counts
as little-endian `u32`. Each count is bounded by 100,000. All XYZ vertices
follow as little-endian `f64` triples, then all zero-based triangle indices
as little-endian `u32` triples. Order and winding are preserved.
`voxel_cut_mesh_sha256` covers this entire representation.

The writer and raw reader check the mesh digest and method flags against
the run. `RecordedVoxelMaterial::decode` rebuilds and validates the solid on
the recorded grid using `CutCellGeometry::from_closed_mesh`. It needs no
source file or CUDA device. The resulting `cut_cell_geometry` provides
fluid volumes, face openings and wall quadrature. The decoder recomputes
both masses and checks net open-face volume flux per unit fluid volume
against the divergence limit. It also checks blocked velocities, dry
cell samples and the pressure gauge. Accepted intervals carry pressure
and viscous loads about the solid centroid. Constructors omit interval
pressure and loads.

Use `voxel_material_publication_bytes_with_cut_cells` to budget a snapshot
including its mesh. `RecordedVoxelMaterial::decode_with_cut_limit` lets
readers reduce the 1280 MiB geometry construction limit, which includes
scratch and retained geometry. The mesh input and field buffers are
bounded separately. The recorded numerical budget must also cover the
simulation's retained geometry and chosen operators. The decoded
`allocated_bytes()` includes retained geometry.

## Archive-kind isolation

Native accepted version1 archives retain SQLite application_id0. Accepted readers
reject any nonzero application_id as unsupported archive kind before interpreting
accepted tables, and recheck this on later operations. Existing native writer
schema/publication semantics are unchanged. Typed diagnostic attempts use separate
RHDP application identity/tables and [diagnostic-recording.md](diagnostic-recording.md);
that reader cannot promote requests, candidates or host observations to accepted
publications. Archive hashes/kind markers prove structural consistency, not source
authenticity or scientific correctness. Cold diagnostic reads execute no model.
