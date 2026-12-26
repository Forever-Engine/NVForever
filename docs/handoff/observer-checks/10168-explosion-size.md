# Is an explosion's model drawn at the size of its blast radius?

Priority: P2
Needs: any save outdoors on level ground, a person at the keyboard (console), screenshots
Spec: #10168, docs/spec-notes/explosion-effects.md §11

NVForever draws the model at the record's radius over the distance of the model's
`BlastRadiusNode` from its origin [hypothesis].

1. `GrenadeFragExplosion` and `MineNVPowderChargeExplosion` use the same model at two radii.
   From one fixed spot, at one hour and field of view, set each off at the same marker with
   `placeatme` and take a screenshot at the same time after the flash, before the smoke
   thins. Report the width and height of the fireball in pixels. If the rule is right the
   two differ by the ratio of the two records' radii.
2. Report whether single puffs and sparks are larger too, or only further apart, and
   whether they fly faster.
3. An explosion whose model has no `BlastRadiusNode`, or whose record has radius 0: is it at
   the model's own size?
