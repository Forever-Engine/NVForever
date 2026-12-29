# ClearMediaLocationControllerOverride

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Call the long spelling once and the registered short spelling twice without installing an override.

```text
PROBE|mlc|1,1,1|
```

[review] Repeated success provides no evidence of a media transition.
The setter currently returns a constant in nvse_unlisted2. A flag without
a media selection consumer would be dead state. Hold until an active
controller can be set and the return to regional selection observed.
