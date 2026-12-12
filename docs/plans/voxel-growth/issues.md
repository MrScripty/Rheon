# Findings on wall-grid growth

## Resolved

- At step 14 on the periodic bracket, changing the velocity grid
  accounted for +0.00844 mN of the +2.23609 mN force gap. Restarting
  pressure also altered the next predictor and wall stress. A run
  carrying pressure alone reduced the magnitude to 0.15069 mN.
  Keep the accepted fine gradients and match the shell to them with
  a single pressure offset. Sealed hydrostatics exercises that offset
  with different constants on the two grids.
- Zero divergence and matching normal rates still allow changes in
  cell-integrated momentum. Pairing adjacent subfaces with one
  connecting interior face adjusts the tangential first moment
  without changing either adjacent divergence. On both 32-step
  expansions the residual X jump was below 2.2 × 10⁻¹⁹ N·s.
- In the 16³ bracket's transition to a full 32³ grid, no artificial
  faces remained. The first version left an 8.25 × 10⁻⁸ N·s X jump.
  A periodic line lying wholly in the new fluid can carry constant
  circulation. Distributing the change over those lines left
  4.34 × 10⁻¹⁹ N·s in the same ten-step case.

## Limits and follow-up

- If there is no eligible transverse boundary or complete periodic
  line, a divergence-free correction can be incompatible with the
  prescribed face rates and the unchanged interior. The residual
  remains visible in the three-component step diagnostic. In a 24³
  centered bracket run the Z residual was about 7.15 × 10⁻¹⁵ N·s
  when X and Y reached full coverage first.
- In the matched 32-interval run the largest remaining force gap
  occurs on the first step. Inspect initial pressure and impulse
  independently of regridding. Balancing a spatial transfer does
  not enforce a common tangential momentum flux throughout time
  integration. The numerical comparison remains separate from
  external validation of a turbulent wake or physical wall stress.
