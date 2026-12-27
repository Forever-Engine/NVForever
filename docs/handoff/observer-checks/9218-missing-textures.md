# What is drawn for a texture that is in no archive: the diffuse, an effect's own?

Priority: P3
Needs: a small test add-on made for this check (below), any save near a flat place, screenshots by day and by night
Spec: #9218, [nif.md](../../spec-notes/nif.md) §6 "Missing textures"

A mod's ash pile names four textures that did not load, and we drew it as a flat glowing
patch under a white puff [observed: player report R-8XV32ZCA]. Ours since #9218: an effect
shape (unlit, particles too) whose own texture is missing is not seen, or is black when it
is opaque; a lit shape with a missing diffuse is white under the scene's light [hypothesis:
both].

Settled: a missing **glow map** leaves the whole surface glowing by its emissive colour
[observed: `p94b_missing_glow_map_9218`, `p94a_missing_glow_map_9218`, 2026-12-27; the heated
Cosmic Knife in a black room].

Copy models of your own install into a private test folder, change only the texture names in
them to names that exist nowhere (NifSkope), and place each beside its unchanged model. Do
not commit the models. One each of:

1. a lit model, only the diffuse's name changed;
2. a blended unlit effect card, its texture's name changed;
3. an additive unlit glow card, the same;
4. an opaque unlit shape, the same;
5. a particle effect (smoke), the same;
6. the ash pile, with all its names changed.

Start the game afresh for the run (a texture loaded earlier must not stand in), and take
each pair at noon and at midnight. For each report: seen or not, its colour, whether it is
lit by the sun and the lamps, whether it glows at midnight, and whether the picture changes
from one start to the next.
