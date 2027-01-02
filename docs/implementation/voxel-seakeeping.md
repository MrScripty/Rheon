# A hull that sails against waves

The [example](../../examples/voxel_seakeeping.rs) tows a hull at a constant speed
against regular waves. It can heave and pitch freely, as in a towing tank:

```sh
cargo run --release --features parallel --example voxel_seakeeping -- 60 0.3 1.25 0.006
```

The arguments are voxels per hull length, the Froude number, and the length and the
amplitude of the waves in hull lengths. Add `cuda` to iterate the pressure on the GPU.

## Setup

- The hull is 3 m long, 0.3 m wide and 0.1875 m deep. It is the third Wigley hull
  that J.M.J. Journée tested in Delft ("Experiments and Calculations on 4 Wigley Hull
  Forms in Head Waves", report 0909, 1992). Its centre of mass and its radius of
  gyration of 0.75 m are those of the model.
- The solver moves with the hull. The water flows past it at the speed of the ship and
  brings the [waves](voxel-stream.md) along, so the hull meets them more often than a
  fixed point would.
- Half of the hull lies in the tank, with a mirror along its middle. It carries the
  mass of the water that this half displaces at rest.
- Voxels are equal from the inlet to a place behind the hull and grow by up to 12% per
  layer outside. The tank ends four hull lengths behind the middle of the hull. It is
  two lengths wide on each side and 1.2 deep.
- Waves and stream fill the tank at the start. The hull starts at rest in them. The
  motion gets measured over the last 4 of 12 periods.

## Results

For a Froude number of 0.3. Heave is the amplitude of the centre of mass over that of the
waves. Pitch is the amplitude in radians times the length of the hull, over 2π times the
amplitude of the waves, as in the Delft report. The phases tell
how far the motion is ahead of the wave crest at the middle of the hull, with a
positive pitch when the bow is down:

| Wave / hull length | Heave | Measured | Phase | Measured | Pitch | Measured | Phase | Measured |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1.0 | 1.04 | 0.97 | 297° | 287° | 0.87 | 0.75 | 148° | 141° |
| 1.25 | 1.27 | 1.38 | 351° | 341° | 1.80 | 1.75 | 207° | 191° |
| 1.5 | 1.00 | 1.05 | 357° | 355° | 1.14 | 1.23 | 249° | 246° |
| 2.0 | 1.00 | 1.06 | 359° | 352° | 0.64 | 0.71 | 262° | 256° |

These runs have 60 voxels per hull length, so the hull is 6 voxels wide and 3.75
deep, and the waves are 0.7 voxels high. The heave differs from the measured one by up to 8%
and the pitch by up to 16%. The motion is up to 16° ahead. Resonance lies near a wave length of
1.25, as in the experiment. Delft repeated that case and found a heave of 1.28 and a pitch of
1.77, so tests in a tank also scatter by a few percent.

With 100 voxels per hull length and a wave length of 1.25, heave is 1.28 at 349° and pitch
1.81 at 208°. That is within 1% and 2° of the result with 60, so the voxels are not what
separates these results from the measured ones.

A run has about 218,000 voxels and 1,800 to 2,200 steps. The second one took 12 minutes with the pressure on the
GPU and four free CPU cores.

## Irregular seas

[`Sea`](../../src/voxel_material/stream/sea.rs) takes the place of `RegularWave` for a
sea under wind. It adds up to 1000 low waves with the JONSWAP spectrum, given by its
significant height, peak period and peakedness. The seed decides about the phases, so
a run can be repeated exactly or with another sea of the same strength.

The speeds below the surface follow linear theory, stretched to the actual surface after
Wheeler. The tests compare the height at one place over 800 periods with the requested
one, and check that water keeps its volume and moves with the surface.

## Limits

- The measured model could also move along the stream a little. Here it can't.
- The waves run along one axis, so the ship can't meet them at an angle, and `Sea` has
  no waves from the sides.
- Green water on deck is possible, but the deck has no walls or openings.
