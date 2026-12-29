# GetLevelUpMenuUnspentPoints

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Read selectors zero and one while closed, record open success and menu mode, then read selectors zero through two immediately.

```text
PROBE|level|0,0,1,1027,0,0,0|
```

[review] Opening the menu succeeded without a positive read. A separate
run sampled selectors zero through three on the next callback while the
same menu was open and again saw only zero. These observations do not
establish the selector contract. Do not substitute the requested budget
or SkillSheet.remaining() until a positive original-game observation
during allocation establishes which page and selector to expose.
