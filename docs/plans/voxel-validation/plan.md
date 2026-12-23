# Desktop example access and engineering checks

Revision 1. Started at f68c132 with existing local changes. One integration
owner. Linux x86-64, Rust 1.92 and the existing egui desktop and solver.
Preserve the current workspace and draft/record formats.

1. Open the requested saved bracket in a separate interactive window.
   Make examples discoverable on startup and support direct draft paths.
   Keep the existing draft decoder, admission checks and simulation owner.
   Check keyboard and pointer access, malformed input and existing edits.
2. Establish independent transient drag and wall shear references and
   compare production step histories across grids. Exercise turbulence
   diagnostics with a reproducible decaying-flow benchmark and a published
   reference. Record resolution limits and any disagreement.
3. Check the integrated release build, native workflow and numerical tests.
   Leave a user-visible bracket open. Document measurements and scope.

Acceptance requires a real loaded bracket on the operator display, an
isolated UI test, and quantitative evidence for each physics case. The
results apply to these cases only. Preserve failures and unmet thresholds.

Implementation and measurements complete. The bracket is open in the
verified release build. See [execution](execution-ledger.md) and the
[remaining limits](issues.md).
