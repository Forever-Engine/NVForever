# Spec note: local mod runtime compatibility and overlap classification

[design, #5598, #6923, #8682] Describes the deterministic, offline static inspection
layer shared by `crates/nvf-settings-layout` (`mod_overlap`, `mod_runtime`) and
`crates/nvf-launcher`. No game data, mod binaries, or third-party DLL source code are
consulted. Every static entry in `mod_overlap::OVERLAPS` and `mod_runtime::KNOWN_DLLS`
cites an existing file in this repository and is enforced by unit tests.

## 1. Goals and non-goals

- **Deterministic, offline, per-folder inspection** [design]: classify any mod folder on
  disk from its already-scanned Data-relative files and top-level files (`app/scan.rs`)
  without requiring internet access or a bundled static list of hundreds of Nexus mods.
- **Honest signals only** [design]: offline static inspection never claims a mod is
  "verified live". It distinguishes verified evidence from unverified local checks:
  1. **Unsupported native DLL / injector** (`UnsupportedDll`, red — `Injector` or
     `DLL only`): known graphics/overlay proxy hooks (`d3d9.dll`, `dxgi.dll`,
     `dinput8.dll`, `reshade64.dll`, etc.) or a pure DLL-only folder whose payload is an
     unemulated 32-bit x86 DLL with no plugins or game assets
     [documented: `docs/design/extender-compat.md` §2; NVForever is a 64-bit Rust/Bevy
     engine and never loads 32-bit x86 DLLs].
  2. **Script connection issues** (`ScriptIssues`, red — `Missing (N)` / `Compile (N)`):
     from the optional on-demand sibling `fnvtool ext connections` scan over active mod
     plugins, any plugin with source-compile fallbacks (`units_kept_bytes > 0`) or
     `unknown` / `unhandled` calls is surfaced with exact counts and function names.
  3. **Partial or stubbed compatibility** (`SomeIssues`, amber — `Partial (DLL)` /
     `Some Issues`): mixed mod folders whose plugins, XML, meshes, textures, or scripts
     still load normally while an unemulated 32-bit helper DLL is skipped, mods with
     stub-only script calls, or mods marked `regressed` in an optional local
     `compat-index.json` catalog.
  4. **Active feature overlap** (`Overlaps`, amber): an enabled mod whose plugin
     (`.esp`/`.esm`/`.esl`) or Data-relative INI/script file matches
     `mod_overlap::OVERLAPS` while at least one overlapping NVForever settings row is
     active (switches on, or slider/list rows moved off default).
  5. **Superseded 32-bit engine fix** (`BuiltIn`, gold): a mod folder whose payload
     consists solely of 32-bit/D3D9 engine patches superseded natively by NVForever (with
     no plugins, loose game assets, or emulated extender scripts). A mixed folder
     containing real game content keeps the informational note in its tooltip without
     marking the whole mod unnecessary.
  6. **Emulated extender / INI / UI plugin** (`Emulated`, green): a mod folder shipping a
     DLL whose script API, INI contract, or UI/audio/animation hook NVForever implements
     natively.
  7. **Verified** (`Verified`, green — `Verified`, `Verified (Static)`, or `Scripts OK`):
     explicitly verified in an optional local `compat-index.json` catalog or confirmed
     clean by the on-demand `fnvtool ext connections` script scan.
  8. **Untested offline** (`Untested`, muted grey): standard plugins, scripts, meshes,
     textures, audio, UI XML, or animations with no detected DLL or overlap blockers
     offline, not yet live-verified or script-checked.

## 2. Data-file overlap matching (`mod_overlap`)

[design] `mod_overlap::OVERLAPS` keeps plugin matching (`files: &[&str]`) for
`.esp`/`.esm`/`.esl` entries and adds optional Data-relative file matching
(`data_files: &[&str]`, normalized ASCII lowercase with `/` separators) so INI-driven
and ScriptRunner-driven mods participate in the same warning table.

- `mod_overlap::find(plugins, row_on)` stays backward-compatible for plugin-only callers.
- `mod_overlap::find_with_files(plugins, data_files, row_on)` checks both enabled plugin
  names and Data-relative file paths (case-insensitive, normalizing `\` to `/` and
  ignoring an optional leading `data/` prefix).
- **Better Flashlight NVSE overlap** [documented: `docs/spec-notes/better-flashlight-ini.md`]:
  `Data\Config\BetterFlashlightNVSE.ini` configures the player's Pip-Boy spotlight while
  the five overlapping NVForever Tweaks > Quality of Life > Flashlight rows
  (`flashlight-colour`, `flashlight-range`, `flashlight-brightness`,
  `flashlight-beam-width`, `flashlight-beam-softness`) also configure it. `Type` and
  `Shadows` are Tweaks-only and are excluded. Where a player has moved an overlapping row
  off its default, the Tweaks row wins; rows left at default take the INI values and do
  not trigger an overlap warning.

## 3. Known DLL classification (`mod_runtime`) and provenance boundaries

`mod_runtime::KNOWN_DLLS` classifies three small, non-destructive advisory categories of
Windows binary filenames. Every entry cites an existing repository document or source
file (`tests::known_dlls_are_unique_lowercase_and_cite_real_repo_sources`), and a ratchet
test (`tests::emulated_table_covers_script_vm_plugins`) enforces that every statically
registered plugin in `crates/fnv-script/src/vm/jip.rs::PLUGINS` is represented.

Provenance is separated explicitly into documented capabilities vs filename-mapping
hypotheses:

- **Documented native/emulated capabilities (`[documented]`):**
  - Statically registered script VM plugins in `crates/fnv-script/src/vm/jip.rs::PLUGINS`
    (`JIP NVSE Plugin`, `lutana_nvse`, `JohnnyGuitarNVSE`, `ShowOffNVSE Plugin`, `kNVSE`,
    `SUP NVSE Plugin`, `AnhNVSE`, `hNVSE`, `lStewieAl's Tweaks`, `UI Organizer Plugin`,
    `MCM Extensions`, `ClimateControl`, `Improved Console`, `ttw_nvse`, `itr-nvse`, `CUI`,
    `Extensions for NVSE`, `JIP PP LN`, `Plugins+`, `HighResLocalMaps`,
    `Engine Optimizations`) [documented: `docs/spec-notes/ext-version.md` and per-extender
    spec notes `ext-knvse.md`, `ext-showoff.md`, `ext-sup1.md`, `ext-anh.md`, `ext-itr.md`,
    `ext-jippp.md`, `ext-nx.md`, `ext-pp.md`, `ext-small.md`, `stewie-modular-inis.md`].
  - Native INI, XML, and UI/audio consumers implemented in-repo: `MCM.dll`
    (`docs/spec-notes/menu-xml.md` §10.2, `docs/spec-notes/mcm.md`), `ModernMinimap.dll`
    (`docs/spec-notes/local-map-ui-service.md`, `docs/spec-notes/menu-xml.md` §11), `yUI`
    (`docs/spec-notes/ysi-ui-injection.md`), `BetterFlashlightNVSE.ini`
    (`docs/spec-notes/better-flashlight-ini.md`), `BetterCaravan.ini`
    (`docs/spec-notes/caravan.md`), `MoonlightNVSE.ini` / `CloudUpgrade.ini`
    (`engine/nvforever/src/sky_ini.rs`), `ManOnFireNVSE.ini`
    (`crates/fnv-game/src/man_on_fire.rs`), `BulletSnap.ini`
    (`crates/fnv-combat/src/bullet_snap.rs`), `Sound Extender`
    (`docs/spec-notes/sound-extender.md`), `Base Object Swapper`
    (`docs/spec-notes/ext-small.md`), and `BookMenuRestored`
    (`docs/spec-notes/ext-version.md`).
  - Documented crash-causing external overlays: `rtsshooks64.dll` and
    `gtiii-osd64-vk.dll` [documented: `docs/design/player-reports.md` §3.2].
- **Advisory filename mappings (`[hypothesis]`):**
  - Mapping specific community archive filenames (including alternate spelling aliases
    such as `showoff_nvse.dll`/`showoffnvse.dll`, `sup_nvse.dll`/`supnvse.dll`,
    `soundextender.dll`/`sound_extender.dll`, xNVSE companion DLLs such as
    `nvse_1_4ng.dll`/`nvse_editor_1_4.dll`, NVHR CPU-variant DLLs `nvhr_*.dll`, standard
    D3D9/DXGI/DirectInput proxy DLL names `d3d9.dll`/`dxgi.dll`/`dinput8.dll`, and
    32-bit original-engine/D3D9 patch filenames under `SupersededNative`) to their
    advisory launcher category is `[hypothesis]` based on public mod archive layouts and
    the documented architectural rule that 64-bit NVForever supersedes 32-bit
    `FalloutNV.exe` memory/tick/D3D9 patches (`docs/design/extender-compat.md` §2,
    `docs/design/graphics-enhanced.md`, `docs/design/sharp-interface.md`,
    `docs/design/generated-lod.md`, `docs/design/player-body.md`, `docs/design/console.md`).
  - No third-party DLL binary, PDB, or implementation source was inspected. Because
    `KNOWN_DLLS` only drives non-destructive UI badges and tooltips (never disabling,
    reordering, or altering game execution), any unmapped filename fails safe to
    `DLL only` or `Partial (DLL)` for player review.

## 4. Non-destructive launcher rules and responsiveness

[design]:
- The launcher never disables, reorders, or removes mods based on compatibility status.
- `--mo2` remains strictly read-only (`docs/design/launcher-mods.md`).
- Initial/refresh folder scanning, TES4 plugin master reading, and loose-file clash
  computation run off the UI thread with live progress reporting (`app/scan.rs`).
- Deep script inspection runs `fnvtool ext connections` on demand on a background thread
  (including source path discovery via `master_sources` inside the worker thread), using
  an exclusively created temporary load-order `.txt` file (`#8446`) with cleanup guard
  installed before writing, non-base-master `--plugin` batching with automatic limit
  bisection, and strict scan-fingerprint binding so results invalidate automatically when
  the active profile, load order, or scanned plugin files change.
