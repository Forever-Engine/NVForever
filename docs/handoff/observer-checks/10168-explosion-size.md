# Is an explosion's model drawn at the size of its blast radius?

Priority: P2
Needs: any save outdoors on level ground, a person at the keyboard (console), screenshots
Spec: #10168, docs/spec-notes/explosion-effects.md §11

NVForever draws the model at the record's radius over the distance of the model's
`BlastRadiusNode` from its origin. That the size goes with the radius is settled
[observed: p95b_explosion_size_in_the_air_10168]; what the radius is divided by is not
[hypothesis].

1. Two explosions of different models, or one beside an object of known size, against the
   sky from a fixed spot and distance: the width in pixels a set time after the blast, and
   the picture's field of view. Then the same in NVForever. If the divisor is right, the
   widths agree for each model, not only their ratio within one.
2. Report whether single puffs and sparks are larger too, or only further apart, and
   whether they fly faster.
3. An explosion whose model has no `BlastRadiusNode`, or whose record has radius 0: is it at
   the model's own size?
