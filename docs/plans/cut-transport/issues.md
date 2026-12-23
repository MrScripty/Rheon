# Scope and issues

The local time integral must be shared by the two cells at a face. A
change only to the scalar Courant number would leave dual mass transport
and momentum unstable. Inspect both operators and independently audit
volume and momentum exchange before acceptance.

The second hydrostatic step at 128³ generated a peak component of
1.1968e-6 m/s with all four combinations of local integration and GPU
strain. The first solve met the 1e-8 m/s check. A diagnostic run found
the largest fraction change in a column with fluid fraction 5.7355e-5
at the water surface. The original unweighted shortest path could collect
roundoff from many distant cells into this column.

Resolved by traversing full-volume cells first and attaching remaining
cells from the existing tree. No pressure, buoyancy or divergence threshold
was relaxed. The 128³ second endpoint now peaks at 1.0012e-10 m/s.

The example's decimal durations exposed a final comparison error on
ten 0.3 ms steps. The clock comparison now allows a forward error bounded
by the number of additions. Ten steps reach 3 ms and nine fail. The actual
accepted time is still printed.

The pressure force at 10 ms changes appreciably when the accepted step
changes. The 2 ms and 0.25 ms runs gave 2.232 and 3.041 N. This is an
accuracy limitation of using large intervals, even when the conservation
and stability tests pass. Keep the new integrator opt-in. The guide
reports the measured loads at four step sizes and distinguishes the
kernel speedup at fixed intervals from the benefit of fewer attempts.
