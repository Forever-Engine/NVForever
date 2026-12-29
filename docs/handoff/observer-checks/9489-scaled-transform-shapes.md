# Does a scale of 1/7 in a transform shape's matrix shrink the collision under it?

Priority: P2
Needs: unattended. Steps 1 and 2: Old World Blues, any save (`cow NVDLC03Higgs`). Step 3: Tale of Two Wastelands.
Spec: #9489; [collision.md](../../spec-notes/collision.md) §3 (Transform matrices)

Known: 15 models have such a matrix; in 8 of them the shape fits the visible mesh only with
the scale dropped [observed: the archives]. `TLFenceBackYard` (0x0003D40D) fits with neither
reading, so it tells the two apart in the game.

NVForever now: the scale is dropped [hypothesis]. The fence then has, besides its own thin
wall, a second box that leans out in front of one side, up to 124 units from it over most of
its length. With the scale applied that box is about 141 by 27 units, 3,100 units away.

1. Fence `xx00C9BB` in `NVDLC03Higgs`, at (34, 1230, 112), turned by 90°: walk straight at
   the middle of it from both sides, starting 300 units off. How far from the fence's line do
   the feet stop on each side? About the player's own radius on both: the scale is applied,
   or the second box does nothing. Up to 124 more on one side: it is dropped.
2. The same at `xx00C9BC`, at (34, 2382, 112).
3. `TranquilityLane`, no quest needed: put the player at (1850, 3425, -1890) and (1900, 3525,
   -1890). Do the feet come to rest near z -1911, in the air, or on the ground near -1985?
   In the air: the scale is applied. Then walk east from (1865, 3492) for 3 s: is the player
   held?

Report the feet every 0.25 s for each step.
