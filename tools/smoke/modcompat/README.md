# Declarative Mod Compatibility & Regression Suite (`tools/smoke/modcompat`)

Cross-platform, clean-room declarative test suite for verifying real Fallout: New Vegas
and TTW mods against NVForever builds.

- **Committed in-repo**: declarative TOML scenario specs (`scenarios/canary/`,
  `scenarios/extended/`, `scenarios/modlists.toml`), portable mod resolver, and strict
  verdict evaluator. Zero game data, zero mod files, zero screenshots, zero private paths.
- **Strictly local (gitignored)**: copy `mods.local.example.toml` to `mods.local.toml`
  and point it at your own legally installed `Fallout New Vegas/Data`, mod folders
  (MO2 `mods/`, Vortex staging, or isolated folders), and optional private reference PNGs.

## Commands

```bash
# Validate all committed scenario TOMLs & clean-room rules (runs in CI)
python tools/smoke/modcompat verify

# List scenarios by tier (canary, extended, native_builtin, out_of_scope)
python tools/smoke/modcompat list
python tools/smoke/modcompat list --tier canary

# Show which mod scenarios touch files changed against origin/main
python tools/smoke/modcompat plan --changed origin/main

# Dry-run local mod resolution without launching the game
python tools/smoke/modcompat dry-run --config tools/smoke/modcompat/mods.local.toml

# Tier 0 static script connection check (seconds, no GPU needed)
python tools/smoke/modcompat run --mode static --tier canary --out target/modcompat-static

# Tier 1 live canary sweep (+ automatic F5 save & cold --load + fnvtool ext mod-log)
python tools/smoke/modcompat run --tier canary --out target/modcompat-canary

# Random 10-mod smoke sample across Tier 2 extended Nexus mods
python tools/smoke/modcompat run --tier extended --smoke-sample 10 --seed 42 --out target/modcompat-sample

# Export sanitized commit-pinned compat-index.json + SHA256SUMS.txt
python tools/smoke/modcompat export-catalog --run target/modcompat-canary/MODCOMPAT-REPORT.json --out target/catalog
```
