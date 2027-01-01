# Do the brown floor patches of Fallout 3's concrete columns glow at night in the original?

Priority: P3
Needs: Tale of Two Wastelands (its own load order, no other mods), unattended, screenshots
Spec: #9219, [nif.md](../../spec-notes/nif.md) §6 (baked shadow patches)

`meshes\architecture\urban\buildingkits\bld03column01.nif` and `bld03column02.nif` each have
a flat, unlit, untextured shape round their foot (`BLD03Column01:5`, `BLD03Column02:5`):
blended by its vertex alpha, 0 to 0.8, with a dark yellow-brown vertex colour, where the
patches of the neighbouring building kit are black. External Emittance is not set
[observed: `fnvtool nif decode` on Tale of Two Wastelands' archive]. NVForever draws the
stored colour, unlit, so on a floor darker than the brown the patch is a yellow-brown band
[observed: our frames at 02:18 with the shapes drawn and hidden].

1. `cow DCworld01` to (54153, -23152, 11601), hour 2.3, `fw` the weather UrbanDeepInner, no
   Pip-Boy light. Look at heading 325, 20 degrees down (the column 0x0A01CC39), then at
   heading 235 (0x0A01CC41); a screenshot of each. FormIDs with the plugin's own index.
2. The same two at hour 12.
3. `disable` each column and take the same four pictures.

Report the mean colour of the floor within 30 units of the column's foot and of the floor
150 units away, with the column and without it. Brighter and yellower than the far floor at
2.3: ours is right and #9219 is the model's own look. No brighter than the floor: the
original darkens the patch by something we miss (the light on it, or an image-space step).
