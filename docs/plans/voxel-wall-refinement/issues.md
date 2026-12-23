# Engineering findings

- Comparing at a prescribed face only tests the boundary assignment.
  Measure the velocity discrepancy one parent cell inward and audit
  the corrected boundary flux separately. In the measured case the
  latter stayed within 8.48 × 10⁻²² m³/s even when the former triggered
  growth.
- Transferring the velocity by averaging opposite faces alone leaves
  nonzero local flux sums. The local cube correction removes the seven
  nonconstant modes. Copying the old block last preserves the overlap.
  Reject the transfer if actual divergence exceeds the configured limit.
- For six nominal intervals a roundoff-sized remainder once requested
  an extra pressure solve. Scaling by its near-zero interval caused a
  compatibility failure. The example includes accumulated rounding
  error when requesting the last interval. Three and six intervals now
  finish at the requested time with the existing pressure checks.
- Re-clipping from a shifted origin changes last-bit centroid coordinates.
  The report checks time, patch uniqueness, area, normal and bin coverage.
  It uses the matched shear columns, regardless of quadratic availability.
- A threshold on boundary speed does not certify pressure or stress error.
  The four-cell case ran faster and retained fewer bytes than growth in
  this transient. The eight-cell case was closer to uniform. Single trial
  timings and a sharp-edged numerical reference do not establish design
  accuracy. Growth requires temporary room for both fine blocks.
- The pressure impulse discrepancy is larger than the shear impulse
  discrepancy. Investigate transient pressure splitting on cut cells
  with independent force and balance checks. One-way flow, extrapolated
  tangential inflow, single phase, and a single enclosing block remain
  restrictions. Two-way momentum coupling and validation against a
  resolved wake remain open.
