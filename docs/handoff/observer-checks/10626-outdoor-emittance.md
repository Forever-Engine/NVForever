# Which shapes with External Emittance take the sky's colour outdoors, without a source?

Priority: P3
Needs: Dead Money (vanilla load order), unattended, screenshots
Spec: #10626, [world.md](../../spec-notes/world.md) §8 "External emittance"

A shape with BSShaderFlags bit 29 on a reference outdoors that has no `XEMI`: in Gomorrah's
courtyard it takes the sunlight colour of the weather on screen [observed: job p165,
0x001730C7, an alpha-blended shape]; Dead Money's wall lantern seems to keep its own warm
colour [observed: job dmb1, one picture, with the bloom of its glass over it; an additive
shape]. NVForever does so by the blending: unlit alpha-blended shapes take the sky's colour,
all others keep their own.

For each place: `tm`, no Pip-Boy light, `fw` the weather, wait for the change, a screenshot;
then `disable` the reference, another, and `enable` it.

1. An additive shape. `cow NVDLC01WestTownN 0 0`, player at (3177, 592, 1028), heading 270,
   looking 15 degrees up, hour 22: the lantern on the wall. Weathers InvertedDaylightWeather
   0x000B362D (sunlight white at night) and HVDustStorm 0x000E3792 (sunlight black at every
   hour).
2. A lit, opaque shape. `cow WastelandNV` to a street lamp without a source, 0x00157D23
   (`nvstreetlight01.nif`, at (-61494, -46315, 5766)), from about 300 units away and below,
   hour 22, the same two weathers.
3. An opaque unlit shape. `cow Lucky38World` to a ceiling lamp, 0x0012A8DF
   (`nv_casding03_clean_on.nif`, at (-1224, 6312, 19517)), from about 200 units below, the same
   two weathers.
4. An alpha-blended one, to check the rule itself. Gomorrah's courtyard, `cow GamorrahWorld`,
   player at (2000, 1900, 1018), heading 129.6, 20 degrees up, hour 22, the same two weathers:
   by the rule the tower's walls are white, then dark.

Report, for each, the shape's colour in both weathers. Dark in HVDustStorm: the shape takes
the sky's colour. The same in both: it keeps its own.
