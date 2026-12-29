# GetHasPhantom

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Check box type and phantom status, two loaded characters, then presence and status of a static reference.

```text
PROBE|shapes|1,0,1,1,1,0|
```

[observed] The box alone was insufficient. Both loaded actors were
positive. A separate uninitialized reference call stopped with a null
reference script error before printing. It established no numeric result.
[decision] Expose a loaded physics character controller in the script
view. An absent controller alone gives no evidence of a phantom.
[hypothesis] Non-character model phantoms remain unverified. Do not infer
them from a trigger flag or from a reference's base record type.
