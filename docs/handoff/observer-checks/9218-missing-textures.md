# Is a particle system drawn white when its texture is in no archive?

Priority: P3
Needs: a save from which the Dead Money fireworks can be set off, or any placed model with a particle system whose texture is missing; screenshots at night
Spec: #9218, [nif.md](../../spec-notes/nif.md) §6 "Missing textures"

NVForever draws the particles as plain white squares, by the system's own colours, alpha and
blending [hypothesis: as the original does effect shapes, `p96a_missing_effect_texture_9218`].

All particle systems of the Dead Money fireworks (`NVDLC01FWEventLoop`) name `FWSpark.dds`,
which is in no archive; so do the model's rays, which are effect shapes and drawn as flat
bars. In the first pictures the particles could not be told from the rays.

1. Photograph the fireworks close up at night, several moments of one burst, or another model
   whose missing texture only particles use.
2. Report whether there are small squares beside the rays, their colour, whether their edges
   are hard, and whether they fade; or that nothing is there but the rays.
