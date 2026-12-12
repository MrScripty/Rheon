//! The filled-box voxel method inside the existing desktop Worker.
use crate::{
    Request, ResultRow, build_identity,
    history::{LiveHistory, PreviewFrame},
    identity, new_recording_path, publish_set_revision, run_sets,
};
use rheon::{
    Axis, GridGeometry, PressureImplementation,
    initial_contents::MAX_CONTENTS_EDGE,
    recording::{
        StepRecorder, voxel_cut_mesh_len, voxel_material_publication,
        voxel_material_publication_bytes_with_cut_cells,
        voxel_material_publication_bytes_with_mask, voxel_material_publication_bytes_with_motion,
    },
    voxel_material::{PressureBackend, SolidMotion},
};
use run_sets::{
    RunSetError,
    configured::ExecutorDeclaration,
    voxel_material::{
        FrozenInput, pressure_backend_label,
        run_set::{self, VoxelRunSetRevision},
    },
};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};
pub(super) const MIB: usize = 1024 * 1024;

/// The default 32³ scene keeps its original host admission ceiling. A full
/// 128³ step can overlap the solver, history and several archive field owners.
fn admission_budget(grid: &GridGeometry) -> usize {
    if grid.cell_len() <= 32usize.pow(3) {
        384 * MIB
    } else {
        2048 * MIB
    }
}

/// Full-resolution data shared by the setup estimate and worker admission.
/// Only mandatory field payload is a hard database lower bound. The estimate
/// also budgets controls, field descriptors and SQLite pages.
pub(super) struct VoxelRecordingPlan {
    pub publication: usize,
    constructor_fields: usize,
    accepted_extra: usize,
}
impl VoxelRecordingPlan {
    pub fn new(
        grid: &GridGeometry,
        thermal: bool,
        has_mask: bool,
        has_box: bool,
        cut: Option<&rheon::CutCellGeometry>,
        open: bool,
        motion: SolidMotion,
    ) -> Result<Self, String> {
        let publication = if let Some(cut) = cut {
            voxel_material_publication_bytes_with_cut_cells(cut, true, thermal, open)
        } else if has_mask {
            voxel_material_publication_bytes_with_mask(grid, true, thermal, open, motion)
        } else {
            voxel_material_publication_bytes_with_motion(grid, true, thermal, has_box, open, motion)
        }
        .map_err(|e| e.to_string())?;
        let overflow = "Voxel field payload overflow";
        let pressure = grid
            .cell_len()
            .checked_mul(size_of::<f64>())
            .ok_or(overflow)?;
        let constructor_fields = [Axis::X, Axis::Y, Axis::Z]
            .into_iter()
            .try_fold(
                pressure
                    .checked_mul(1 + usize::from(thermal))
                    .ok_or(overflow)?,
                |sum, axis| sum.checked_add(grid.face_len(axis).checked_mul(size_of::<f64>())?),
            )
            .ok_or(overflow)?;
        // RVM17 repeats the source mesh, two phase masses and three transport
        // control bytes on each step. Accepted steps also include 12 load scalars.
        let (constructor_fields, accepted_extra) = if let Some(cut) = cut {
            (
                constructor_fields
                    .checked_add(voxel_cut_mesh_len(cut.source_mesh()))
                    .and_then(|n| n.checked_add(19))
                    .ok_or(overflow)?,
                pressure
                    .checked_add(12 * size_of::<f64>())
                    .ok_or(overflow)?,
            )
        } else {
            (constructor_fields, pressure)
        };
        Ok(Self {
            publication,
            constructor_fields,
            accepted_extra,
        })
    }

    pub fn minimum_database(&self, steps: usize) -> Result<u64, String> {
        let fields = u64::try_from(self.constructor_fields).map_err(|_| "Voxel field size")?;
        let pressure = u64::try_from(self.accepted_extra).map_err(|_| "Voxel pressure size")?;
        let steps = u64::try_from(steps).map_err(|_| "Voxel interval count")?;
        fields
            .checked_add(pressure)
            .and_then(|n| n.checked_mul(steps))
            .and_then(|n| n.checked_add(fields))
            .ok_or_else(|| "Voxel archive minimum overflow".into())
    }

    pub fn check_limits(
        &self,
        steps: usize,
        limits: rheon::recording::RecordingLimits,
    ) -> Result<(), String> {
        if self.publication > limits.max_record_bytes {
            return Err(format!(
                "Voxel accepted publication requires a per-record limit of at least {} MiB",
                self.publication.div_ceil(MIB)
            ));
        }
        // Lower bound only. SQLite metadata and filesystem capacity can still fail.
        let minimum = self.minimum_database(steps)?;
        if minimum > limits.max_database_bytes {
            return Err(format!(
                "Voxel fields alone require {} MiB. Increase the database cap or reduce the interval count.",
                minimum.div_ceil(MIB as u64)
            ));
        }
        Ok(())
    }

    pub fn recommended_intervals(&self, database_bytes: u64) -> Result<usize, String> {
        // Leave 2% for SQLite page overhead and 64 KiB for the schema.
        // The publication bound already includes a per-step metadata reserve.
        let record = u64::try_from(self.publication).map_err(|_| "Voxel publication size")?;
        let constructor = record
            .checked_sub(u64::try_from(self.accepted_extra).map_err(|_| "Voxel pressure size")?)
            .ok_or("Voxel constructor size")?;
        let Some(available) = database_bytes
            .checked_sub(database_bytes / 50)
            .and_then(|n| n.checked_sub(65536))
            .and_then(|n| n.checked_sub(constructor))
        else {
            return Ok(0);
        };
        usize::try_from((available / record).min(10_000)).map_err(|_| "Voxel interval count".into())
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PauseState {
    #[default]
    Running,
    Requested,
    Paused,
}

#[derive(Default)]
pub(crate) struct VoxelPause {
    state: Mutex<PauseState>,
    resumed: Condvar,
}

impl VoxelPause {
    pub(crate) fn state(&self) -> PauseState {
        *self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn set_requested(&self, requested: bool) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if requested {
            if *state == PauseState::Running {
                *state = PauseState::Requested;
            }
        } else {
            *state = PauseState::Running;
            self.resumed.notify_one();
        }
    }

    pub(crate) fn cancel(&self, cancel: &AtomicBool) {
        let _guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cancel.store(true, Ordering::Release);
        self.resumed.notify_one();
    }

    fn wait_before_interval(&self, cancel: &AtomicBool) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = self
            .resumed
            .wait_while(state, |state| {
                if *state == PauseState::Running || cancel.load(Ordering::Acquire) {
                    return false;
                }
                *state = PauseState::Paused;
                true
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !cancel.load(Ordering::Acquire)
    }
}

#[derive(Clone)]
pub(crate) struct VoxelRequest {
    pub revision: Arc<VoxelRunSetRevision>,
    rerun_spec: Option<Arc<FrozenInput>>,
    /// Actual overlapping retained host payload charged by the production App
    /// before staged constructor adoption.
    pub retained_payload_bytes: usize,
}
impl VoxelRequest {
    pub(crate) fn new(revision: VoxelRunSetRevision) -> Self {
        Self {
            revision: Arc::new(revision),
            rerun_spec: None,
            retained_payload_bytes: 0,
        }
    }

    pub(crate) fn switch_pressure(&mut self, backend: PressureBackend) -> Result<(), RunSetError> {
        let spec = self.revision.members[0]
            .spec
            .with_pressure_backend(backend, executor())?;
        self.rerun_spec = Some(Arc::new(spec));
        Ok(())
    }

    pub(crate) fn spec(&self) -> &FrozenInput {
        self.rerun_spec
            .as_deref()
            .unwrap_or_else(|| &self.revision.members[0].spec)
    }

    pub(crate) fn owned_capacity(&self) -> Result<usize, RunSetError> {
        let mut bytes = self.revision.owned_capacity()?;
        if let Some(spec) = &self.rerun_spec {
            bytes = bytes
                .checked_add(spec.owned_capacity()?)
                .and_then(|n| n.checked_add(2 * std::mem::size_of::<usize>()))
                .ok_or(RunSetError::Invalid("voxel request recipe capacity"))?;
        }
        Ok(bytes)
    }
}
pub(crate) fn executor() -> ExecutorDeclaration {
    ExecutorDeclaration {
        id: "rheon-desktop-voxel-material-serial-v1".into(),
        source_revision: build_identity::executor_revision("desktop-voxel-material-v1"),
        build_provenance: build_identity::material_sha256().map(str::to_owned),
    }
}
pub(crate) fn validate(request: &Request) -> Result<(), String> {
    let voxel = request.voxel.as_ref().ok_or("Voxel request required")?;
    voxel.revision.validate().map_err(|e| e.to_string())?;
    if request.material.is_some()
        || request.saved_set.is_some()
        || request.configured_set.is_some()
        || request.emitter.is_some()
        || request.collision_mesh.is_some()
        || request.observe
        || request.force_fields.iter().any(Option::is_some)
        || (!request.force_fields.is_empty() && request.force_fields.len() != 1)
        || request.methods != [PressureImplementation::JacobiPcgV1]
        || request.threads != 1
    {
        return Err("Voxel materials require one serial pressure track with their own boundary and solid settings".into());
    }
    let spec = voxel.spec();
    if !spec.pressure_backend().is_compiled() {
        return Err(format!(
            "{} requires a build with the cuda feature on x86-64 Linux",
            pressure_backend_label(spec.pressure_backend())
        ));
    }
    let p = spec.execution();
    if p.executor != executor()
        || p.requested_steps != request.steps
        || p.requested_dt_s.to_bits() != request.requested_dt.to_bits()
        || p.recording.limits() != request.recording_limits
    {
        return Err("Voxel immutable schedule, recording policy or compiled executor declaration differs; inspect original intent or capture a new supported run".into());
    }
    // This temporary restores only immutable authoring IDs, never solver arrays.
    let initial = spec.initial_editor().map_err(|e| e.to_string())?;
    let grid = initial.document().geometry();
    let n = grid.counts();
    let h = grid.spacing();
    let side = h[0] * n[0] as f64;
    if n != [request.size as usize; 3]
        || n[1] != n[0]
        || n[2] != n[0]
        || h[1].to_bits() != h[0].to_bits()
        || h[2].to_bits() != h[0].to_bits()
        || grid.origin().iter().any(|&v| v != 0.0)
        || !(0.001..=100.0).contains(&side)
        || side.to_bits() != request.domain_side.to_bits()
    {
        return Err(format!(
            "Voxel native execution requires a 4–{MAX_CONTENTS_EDGE} cubic equal-spacing zero-origin domain of side 0.001–100 m. Original data remain inspectable without rescaling."
        ));
    }
    if !(16..=96).contains(&request.history_budget_mib) || request.recording_directory.is_empty() {
        return Err(
            "Voxel execution requires a 16–96 MiB preview budget and caller-owned output directory"
                .into(),
        );
    }
    let history_budget = request.history_budget_mib * MIB;
    let solid_mask_bytes = spec
        .restore_solid_mask()
        .map_err(|e| e.to_string())?
        .as_ref()
        .map_or(0, rheon::SolidMask::allocated_bytes);
    LiveHistory::plan_resolution(
        request.preview_edge()?,
        request.steps,
        1,
        history_budget
            .checked_sub(8192 + solid_mask_bytes)
            .ok_or("Voxel history budget")?,
        request.preview_resolution.exact(),
    )?;
    let thermal = spec.thermal().is_some();
    let open = !spec.open_boundaries().is_empty();
    let recording = VoxelRecordingPlan::new(
        grid,
        thermal,
        spec.has_solid_mask(),
        spec.solid_planes().is_some(),
        spec.cut().map(|c| c.geometry()),
        open,
        spec.solid_motion(),
    )?;
    recording.check_limits(request.steps, request.recording_limits)?;
    let publication = recording.publication;
    // Four recipe/manifest owners at the deepest no-replace serialization
    // boundary, two bounded JSON buffers and temporary authoring/constructor
    // scratch. Arc-shared geometry is charged under solver payload. Also
    // allow a retained decoded geometry and an independent offline rebuild.
    let request_capacity = request
        .methods
        .capacity()
        .checked_mul(std::mem::size_of::<PressureImplementation>())
        .and_then(|n| {
            request
                .force_fields
                .capacity()
                .checked_mul(std::mem::size_of::<Option<rheon::ForceSnapshot>>())
                .and_then(|c| n.checked_add(c))
        })
        .and_then(|n| {
            request
                .prior_run_ids
                .capacity()
                .checked_mul(std::mem::size_of::<u64>())
                .and_then(|c| n.checked_add(c))
        })
        .and_then(|n| n.checked_add(request.recording_directory.capacity()))
        .and_then(|n| n.checked_add(std::mem::size_of::<Request>()))
        .ok_or("Voxel request capacity overflow")?;
    let rebuild = if let Some(model) = spec.cut() {
        let cut = model.geometry();
        cut.allocated_bytes()
            .checked_add(cut.construction_bytes())
            .and_then(|n| n.checked_add(cut.source_mesh().allocated_bytes()))
            .ok_or("Voxel geometry reserve overflow")?
    } else {
        0
    };
    let staging = voxel
        .owned_capacity()
        .map_err(|e| e.to_string())?
        .checked_sub(voxel.revision.members[0].spec.cut_bytes())
        .and_then(|n| n.checked_sub(voxel.rerun_spec.as_ref().map_or(0, |s| s.cut_bytes())))
        .and_then(|n| n.checked_add(request_capacity))
        .and_then(|n| n.checked_mul(4))
        .and_then(|n| n.checked_add(2 * run_sets::voxel_material::MAX_BYTES as usize + 80 * MIB))
        .ok_or("Voxel staging capacity overflow")?;
    if staging
        > if spec.cut().is_some() {
            176 * MIB
        } else {
            128 * MIB
        }
    {
        return Err("Voxel immutable input/staging reserve exceeded".into());
    }
    let reserved = [
        p.numerical_memory_limit_bytes,
        if thermal {
            grid.cell_len() * std::mem::size_of::<f64>()
        } else {
            0
        },
        history_budget,
        publication,
        publication,
        publication,
        publication,
        staging.max(128 * MIB),
        rebuild,
        voxel.retained_payload_bytes,
    ]
    .into_iter()
    .try_fold(0_usize, |n, c| n.checked_add(c))
    .ok_or("Voxel admission capacity overflow")?;
    let budget = admission_budget(grid);
    if reserved > budget {
        return Err(format!(
            "Voxel enumerated reserved payload {reserved} exceeds {} MiB. Reduce the preview budget or close retained results explicitly.",
            budget / MIB
        ));
    }
    Ok(())
}
fn publish(request: &Request, set: &VoxelRunSetRevision, name: &str) -> Result<(), String> {
    publish_set_revision(request, name, |path| set.save_new(path))
}
pub(crate) fn run(
    mut request: Request,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
    history: &LiveHistory,
) -> Result<Vec<ResultRow>, String> {
    validate(&request)?;
    let pause = history
        .voxel_pause
        .as_ref()
        .ok_or("Voxel interval controls unavailable")?;
    let voxel = request.voxel.as_ref().ok_or("Voxel request required")?;
    let mut set = (*voxel.revision).clone();
    let parent = set.digest().map_err(|e| e.to_string())?;
    let old_id = set.members[0].attempt.as_ref().map(|a| a.expected_run_id);
    let mut id = identity::new_identity("voxel-material-v1");
    while request.prior_run_ids.contains(&id.run_id) || old_id == Some(id.run_id) {
        id = identity::new_identity("voxel-material-v1");
    }
    set.members[0].attempt = None;
    set.parent_sha256 = Some(parent);
    if let Some(spec) = &voxel.rerun_spec {
        set.members[0].spec = (**spec).clone();
    }
    #[cfg(test)]
    if let Some(gate) = &request.failure_gate {
        gate.reached.send(()).map_err(|e| e.to_string())?;
        gate.release
            .lock()
            .map_err(|e| e.to_string())?
            .recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| e.to_string())?;
    }
    // Construct from captured geometry/coefficient bits, never scalar side/n.
    let mut sim = set.members[0].spec.construct().map_err(|e| e.to_string())?;
    let run =
        run_set::bound_run(&set.members[0].spec, &sim, id.clone()).map_err(|e| e.to_string())?;
    let grid = sim.state().geometry();
    let thermal = sim.thermal_config().is_some();
    let open = !sim.state().open_boundaries().is_empty();
    let publication_limit = if let Some(cut) = sim.state().cut_cell_geometry() {
        voxel_material_publication_bytes_with_cut_cells(cut, true, thermal, open)
    } else if sim.state().solid_mask().is_some() {
        voxel_material_publication_bytes_with_mask(grid, true, thermal, open, sim.solid_motion())
    } else {
        voxel_material_publication_bytes_with_motion(
            grid,
            true,
            thermal,
            sim.state().solid_box().is_some(),
            open,
            sim.solid_motion(),
        )
    }
    .map_err(|e| e.to_string())?;
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled before voxel output preparation; previous results retained".into());
    }
    // This existing helper may create the requested parent directory. All
    // policy/executor/resource refusal above precedes that side effect.
    let root =
        new_recording_path(&request.recording_directory, "voxel-set")?.with_extension("voxelset");
    std::fs::create_dir(&root)
        .map_err(|e| format!("Voxel attempt directory {}: {e}", root.display()))?;
    request.recording_directory = root.to_string_lossy().into_owned();
    publish(&request, &set, "intent.json")?;
    let archive = root.join("run.sqlite");
    set.parent_sha256 = Some(set.digest().map_err(|e| e.to_string())?);
    set.members[0].attempt = Some(run_sets::RunAttempt {
        attempt_id: format!("voxel-run-{}", id.run_id),
        archive_relative_path: "run.sqlite".into(),
        expected_run_id: id.run_id,
        expected_source_revision: id.source_revision,
        finalized: None,
    });
    publish(&request, &set, "started.json")?;
    let mut recorder =
        StepRecorder::create(&archive, run, request.recording_limits).map_err(|e| {
            format!(
                "Voxel recording create {}: {e}; immutable started intent retained",
                archive.display()
            )
        })?;
    let inspector = &history.carrier_inspectors[0];
    let mut seconds = 0.0;
    let mut iterations = 0;
    let mut divergence = 0.0_f64;
    let mut cancelled = false;
    let mut pixels = Vec::new();
    let result: Result<(), String> = (|| {
        let append_and_present = |sim: &rheon::voxel_material::VoxelMaterialSimulation,
                                  recorder: &mut StepRecorder,
                                  elapsed| {
            let step =
                voxel_material_publication(sim, recorder.recorded_count(), publication_limit)
                    .map_err(|e| e.to_string())?;
            recorder.append(&step).map_err(|e| {
                format!(
                    "Voxel generation {} append not confirmed at {}: {e}; do not retry",
                    sim.state().generation(),
                    archive.display()
                )
            })?;
            drop(step);
            let frame = PreviewFrame::capture_voxel(sim, history.preview_edge, elapsed)
                .and_then(|frame| history.publish(0, frame));
            frame.map_err(|e| {
                format!(
                    "Voxel generation {} recorded but not presented: {e}",
                    sim.state().generation()
                )
            })
        };
        append_and_present(&sim, &mut recorder, 0.0)?;
        inspector.reload(&archive, request.recording_limits)?;
        inspector.ensure_timestep(0)?;
        for step in 0..request.steps {
            if !pause.wait_before_interval(cancel) {
                cancelled = true;
                return Err(
                    "Cancelled; acknowledged voxel recording/appearance prefix retained".into(),
                );
            }
            history.begin_step(0, step)?;
            let start = Instant::now();
            let advanced = sim.step(request.requested_dt, |_| cancel.load(Ordering::Relaxed));
            history.end_step()?;
            let report = advanced.map_err(|e| {
                cancelled = matches!(e, rheon::voxel_material::VoxelMaterialError::Cancelled);
                e.to_string()
            })?;
            let elapsed = start.elapsed().as_secs_f64();
            seconds += elapsed;
            iterations += report.projection.pressure.iterations;
            divergence = divergence.max(report.projection.actual_divergence_max);
            append_and_present(&sim, &mut recorder, elapsed)?;
            progress.fetch_add(1, Ordering::Relaxed);
            #[cfg(test)]
            if progress.load(Ordering::Relaxed) == 1
                && let Some(gate) = &request.progress_gate
            {
                gate.reached.send(()).map_err(|e| e.to_string())?;
                gate.release
                    .lock()
                    .map_err(|e| e.to_string())?
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .map_err(|e| e.to_string())?;
            }
        }
        let n = sim.state().geometry().counts()[0];
        pixels
            .try_reserve_exact(n * n)
            .map_err(|e| format!("Voxel thumbnail allocation: {e}"))?;
        if pixels.capacity() > MAX_CONTENTS_EDGE * MAX_CONTENTS_EDGE {
            return Err("Voxel thumbnail actual-capacity budget".into());
        }
        pixels.resize(n * n, 0);

        for k in 0..n {
            for j in 0..n {
                for i in 0..n {
                    pixels[i + n * k] = pixels[i + n * k].max(crate::history::voxel_density(
                        sim.state(),
                        i + n * (j + n * k),
                    ));
                }
            }
        }
        Ok(())
    })();
    let outcome = if result.is_ok() {
        "completed"
    } else if cancelled {
        "cancelled"
    } else {
        "failed"
    };
    let detail = match &result {
        Ok(()) => format!(
            "{} accepted voxel intervals; actual elapsed {}s; maximum requested dt{}s; no restart claim",
            request.steps,
            sim.state().time(),
            request.requested_dt
        ),
        Err(e) => format!(
            "{e}; accepted generation {}; acknowledged publications {}; accepted tail may be unrecorded",
            sim.state().generation(),
            recorder.recorded_count()
        ),
    };
    recorder
        .finish(outcome, &detail, Some(sim.state().generation()))
        .map_err(|e| {
            format!(
                "{detail}; voxel terminal status not confirmed at {}: {e}; preserve exact path",
                archive.display()
            )
        })?;
    drop(recorder);
    let parent = set.digest().map_err(|e| e.to_string())?;
    let member = &mut set.members[0];
    let pin = run_set::pin_closed(
        member.attempt.as_mut().ok_or("Voxel attempt missing")?,
        &root,
        &member.spec,
    );
    set.parent_sha256 = Some(parent);
    publish(&request, &set, "finished.json")?;
    pin.map_err(|e| {
        format!(
            "Voxel closed archive not pinned at {}: {e}; retain immutable manifests",
            archive.display()
        )
    })?;
    result?;
    Ok(vec![ResultRow {
        method: PressureImplementation::JacobiPcgV1,
        label: request.track_label(0),
        seconds,
        iterations,
        divergence,
        bytes: sim.allocated_bytes(),
        time: sim.state().time(),
        pixels,
        particle_report: None,
    }])
}
