# JIP PP LN's functions (2026-11-01, #1019)

The ten JIP PP LN functions, built in `crates/fnv-extender/src/nvse_jippp.rs`. Sources: the
GECK wiki export [documented: the page named], and probe set `jipppln` of
`tools/capture/jip_probes.py`, captured in the game (§3) [observed: jipppln, golden
`jip/jipppln.json`, private]. Rows not tagged `observed` are the wiki's, or NVForever's
own choice where the wiki says nothing.

## 1. Runtime node lists

JIP PP LN keeps, for each base form or reference, the list of its InsertNode and
AttachModel calls ("RuntimeNodes") [documented: HasRuntimeNode, CopyRuntimeNodes].
NVForever keeps the same list (`Game::jippp.nodes`): every InsertNode and AttachModel
call (`crate::nif_blocks`) adds its `"Target|Name"` spec, and removes it with modes 0 and
2 [documented: AttachFormModel's addOrRemove table; InsertNode's], with the plugin whose
script called. A spec without `|` is refused (0) and not kept. The scene mirror adds the
node only with modes 1 and 3; a remove leaves the mirror as it is (mode 0 waits for the
3D to load again; mode 2's instant removal of an inserted node is a follow-up).
A reference's InsertNode entries go into each of its drawn models that has the target
and lacks the node, each frame (`Game::insert_runtime_nodes`): a model drawn after the
call (a Script Runner file runs at a load before the player's 3D is told) and one drawn
anew (the player's body rebuilt) get them, once per drawn model [hypothesis: the list's
nodes are part of the 3D whenever it is built]. The frame's pass goes over the forms
whose 3D the mirror holds (and the player's equipped weapon), not over every list: a load
order can keep lists for thousands of forms, few of them drawn. Every form with a list is
watched from the frame after it gets one, so the engine tells its 3D when it is drawn
and the pass finds it then [design]. On the player one call goes into both
models, third and first person [hypothesis: B42 True Leaning inserts under `Camera1st`,
a node of the first-person skeleton only, and names no model; observed: its
`ln_B42Leaning.txt`].
A node a script takes out of a drawn model stays out of that model, though its entry
stays in the list: RemoveNifBlock's block with what is under it [hypothesis: what is
under it goes with it, and the list does not undo the removal], and the old name of
RenameNifBlock's [documented: RenameNifBlock changes the block's name,
nif-script-root-renames.md; hypothesis: the list does not undo the rename]. It goes in
again when that model is drawn anew (another identity, or its 3D forgotten) or
InsertNode is called for it again [hypothesis: the list is applied when the 3D is built
and by the call, not over a script's later change]. A model told without an identity
counts as the same one until its 3D is forgotten [design: nothing else tells the two
apart].

| Function | NVForever |
|---|---|
| HasRuntimeNode `object query [mode]` | 2 an AttachModel entry, 1 an InsertNode entry, of exactly that spec (case-sensitive); explicit 0 matches an inserted node's exact name (RHS after `\|`, stripping optional `^`, case-sensitive, not substrings, LHS, sparse target paths, or AttachModel); omitting `mode` or passing other values returns 0. Note: this differs from the GECK wiki's prose for mode 0 ("nodes that contain this path") because live JIP PP LN 57.54 returned 0 for target paths, substrings, and omitted mode (reconciling the 2026-11-01 `jipppln` capture); on placed references `HasRuntimeNode` also returned 0 in `jippp_01`, while NVForever keeps existing per-FormId lookup [documented; observed: 2026-12-28 JIP PP LN 57.54, probe `jippp_01_has_and_get_runtime_nodes` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`] |
| CopyRuntimeNodes `to from [mode]` | 0 replaces `to`'s list with a copy of `from`'s (safely removing replaced inserted nodes on drawn targets), 1 appends it, replaying copied inserted nodes onto drawn targets and equipped weapons; 1 when `to` is a form or reference [documented; hypothesis: an empty source succeeds]. A script of no plugin (the console, a runtime-compiled script) copies nothing and gives 0 [observed: jipppln] |
| ClearRuntimeNodes `object` | the calling plugin's entries dropped, the others kept; the number dropped [documented: "Nodes created by other mods are left intact", the `> 0` example]. A script of no plugin clears nothing and gives 0, even right after its own InsertNode [observed: jipppln]. Inserted nodes (including `^` parent helpers unwrapped safely via `SceneEdit::RemoveInserted` [design]) go from drawn references and equipped weapons at once; attached-model entries drop from the list without enrolling the per-reference `nif_attachments` producer |
| AttachFormModel `target form mode "node\|suffix"` | `form`'s model (MODL) stored canonically with its `[*suffix*]` prefix under `node` (the root without one), and `form`'s own entries copied after it with nested suffixes composed cleanly [design]; modes 1/3 add, 0/2 remove; mode 3 on a drawn reference emits legacy `SceneEdit::Attach` without enrolling the per-reference `nif_attachments` producer; 1 on success [documented]. Success is the form having a model; a remove gives 1 whether or not the entry was there [observed: jipppln, a second remove gives 1 again] |

The reference AttachModel producer applies suffixes to its own source nodes and
implements modes 0/1/2/3 with exact instance ownership
([nif-attachments](nif-attachments.md)). When `InsertNode` is recorded on the
base form of the player's currently equipped weapon, NVForever also replays that
base form's `InsertNode` entries onto the player's drawn models (`PLAYER_REF`,
both third and first person) immediately and on `Game::insert_runtime_nodes`
[design]. General base-form-wide replay (for non-equipped weapons or other base
forms), CopyRuntimeNodes/ClearRuntimeNodes attachment ownership, and
AttachFormModel removal/replay remain follow-ups; list operations alone do not
qualify drawing.

## 2. The rest

| Function | NVForever |
|---|---|
| GetActiveEffectsInfo `[filter] [temp]` | a list of string maps, one per active effect on the actor: Form, BaseEffect, Caster, MetaData (the effect's id), Magnitude, TimeLeft, Duration, Flags [documented]. Filter 1 enchantments, 2 spells, 3 ingestibles, or a base effect / magic item form; temp 0 permanent only (abilities, worn enchantments), 1 temporary only, 2 both (default) [documented]. `Flags` reads `ActiveEffect::flags` (round-tripped through `SetActiveEffectsInfo` [observed: 2026-12-28 JIP PP LN 57.54, probe `jippp_02_active_effects_info_flags` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`, `SETFLAGS|old=14|new=6`]; newly applied effects start at 0 in NVForever because bitfield semantics are undocumented/experimental [design], and `.fos` `FosActiveEffect::flags` is preserved on save import [design: save-format field preservation]); a permanent effect's TimeLeft and Duration read 0. With nothing to list, no array (`ar_Size` −1), not an empty one [observed: jipppln & `jippp_02_active_effects_info_flags`] |
| SetActiveEffectsInfo `array` | each map's Magnitude, TimeLeft (clamped to Duration), Duration, and Flags written to the effect of that MetaData [documented; observed: 2026-12-28 JIP PP LN 57.54, probe `jippp_02_active_effects_info_flags` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`]; a per-second value change scales with the magnitude, while an already-applied modifier keeps its applied amount |
| GetCalculatedWeaponDegradation `[weapon] [ammo]` | health points lost per shot: the WEAP override (DNAM flags2 bit 7) else fDamageToWeaponValue, then the ammunition's Weapon Condition Mod effects in order (combat-rules.md §17). Without arguments (or when a non-WEAP form is passed) uses the actor's equipped weapon; with an explicit weapon and omitted or non-AMMO second argument uses the weapon's own (NAM0); explicit null ammo (`0`) returns 0. Note: in JIP PP LN 57.54, the base command requires a weapon argument at compile time while 0-arg is provided by `GetCalculatedWeaponDegradationCOND` [documented; observed: 2026-12-28 JIP PP LN 57.54, probe `jippp_04_sync_position_alt_and_degradation_cond` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`] |
| GetControlCodeByID `control type` | type 0 the key, 255 for a control with no key [observed: jipppln, Attack]; 1 the mouse button as GetControl gives it (256 + n), −1 for none [documented: the types; observed: jipppln, −1; hypothesis: the mouse code's form]; 2 and 3 −1 [decision: NVForever binds no controller or joystick to the controls]. The game gives the controller's map for type 2 (0, 0, 4096 and 16384 for controls 0, 4, 5 and 7) [observed: jipppln], so those four lab rows differ by this decision |
| ClampToGround | on a reference, waits for the engine, which knows the ground (`Game::take_clamp_requests`) [documented: the page]; 0. The engine takes the requests right after the scripts ran (nvf-play `script::apply_clamps`, #9198) and puts the reference's origin on the first collision straight below it, from 2 units above the origin, its own collision, character and hit volumes left out (`PhysState::clamp_ground`), moved as SetPos moves it, so its collision and model follow [hypothesis: the origin, not its model's bottom, goes to the ground; observer check 9198-clamp-to-ground]. Outside the place physics holds, in a cell not loaded, or with nothing below within 100,000 units, the reference stays where it is and the request is dropped, not kept for later [design]. A base form as the calling object stops the script, as a function called on no reference does (`VmError::NoReference`, which non-strict runs do not skip either) [observed: jipppln, "script call failed"] |
| RefreshInventoryWeight | nothing [decision: NVForever reckons the carried weight at each read, `World::carried_weight`] |

## 3. The capture

[observed: jipppln, 2026-11-01] The probe game's `jip_nvse.dll` is JIP LN's and names
none of these functions, so for the run only, with both game locks held, JIP PP LN was put
in its place and JohnnyGuitar's `bJIPFixes` set to 0 (JohnnyGuitar's version check
otherwise stops the game with a message box). Afterwards JIP LN was put back and checked
by its hash, and the ini line restored. `bJIPFixes` changes JohnnyGuitar's fixes to JIP
LN's functions; it names none of these ten [hypothesis]. Every writing step clears what it
added in the same step, but ClearRuntimeNodes from the probe's own script cleared
nothing (§1), so the probe's entries stayed in that game session; nothing was saved.
31 rows came back, and one script error (ClampToGround on a base form).

Lab `L5.ext.jipppln` (other machine, 2026-11-01, before the ClampToGround fix): 27 of 31
rows equal; the four GetControlCodeByID type 2 rows differ by NVForever's decision (§2),
and NVForever gave `jpp.clamp.base` a value. Since the fix `fnvtool ext queries` lists
that step as an error, as the golden does, and the other 31 rows are as before
[observed: 2026-11-06, full data; the golden is not on this machine, so the lab was not
run again].

## 4. JIP PP LN 57.54 full opcode & extension audit (2026-12-28)

[observed: 2026-12-28, Fallout: New Vegas 1.4.0.525 (`040020D0`) + xNVSE 6.4.9 + JIP PP LN 57.54 (`jip_nvse.dll`), isolated staging copy, catalog `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`; zero DLL, PDB, header, or source consulted]

- **Sparse node paths & `SetNifBlockTranslation` mode arg:** `ModelHasBlock`, `GetNifBlockTranslation` (standard array return), and `SetNifBlockTranslation` match literal node names first (preserving nodes whose own name contains `\`) and fall back to JIP PP LN sparse paths (`"Bip01\\Bip01 Head"` matches `"Bip01 Head"` under ancestor `"Bip01"`, `"NoSuchParent\\Bip01 Head"` returns 0), and `SetNifBlockTranslation` 6th `mode` arg applies `0` local set / `1` additive local / `2` world-to-local (verified exact to `0.00` units on a placed weapon's non-animated `"ProjectileNode"` block) [documented: GECK Wiki `SetNifBlockTranslation`; observed: probe `jippp_03_sparse_nif_paths_and_translation_modes`]. Both are wired across `crates/fnv-game/src/nif_blocks.rs` and `engine/nvforever/src/nif_mirror.rs` (`find` and `find_ref`).
- **All 18 JIP PP LN 57.54 opcodes (`0x2943`–`0x2954` / `10563`–`10580`) wired & registered in `schemas/script/command_opcodes.json` and `schemas/script/functions.json` (aliases and argument arities verified by `nvse.log` `RegisterCommand` and live `CompileScript` matrices):**
  - `GetRuntimeNodes` (`0x2947`): returns `ar_Null` (`-1`) when empty, else a `StringMap` mapping `"\\<target><what>"` to `3` (`InsertNode`) or `2` (`AttachModel`) [observed: probe `jippp_01_has_and_get_runtime_nodes`].
  - `SynchronizePositionAlt` / `SyncPosAlt` (`0x294B`): `child.SyncPosAlt [mode] [targetRef] [nodeName] [extra]`; `0` args detaches and returns `1` if `child` was synced else `0`; `mode == 0` or missing target detaches and returns `0`; any non-zero `mode` (`1..=8` observed on loaded refs) with a valid target immediately jumps `child` on the same tick and continuously syncs both position and rotation to `nodeName` (or target root when omitted or unresolved — passing a made-up node name `"NoSuchNodeXYZ"` and passing an array arg3 behaved identically, both falling back to target root + rotation; arg4 values `0`, `1`, `10`, `50` produced `0.0` position/rotation difference) and returns `1` [observed: probes `jippp_04_sync_position_alt_and_degradation_cond` & `jippp_05_sync_modes_rotation_and_arg4`; hypothesis: unloaded/cross-cell mode differences and any non-zero arg4 semantics remain unobserved].
  - `ModSynchronizedPosition` / `ModSyncedPos` (`0x294C`): `child.ModSyncedPos x y z [mode]` (3 required + 1 optional); detaches active sync (`IsSynchronized -> 0`) and returns `0`; for omitted/`0`/`2` `mode` (`!= 1`), immediately moves `child` to `target_node_world_pos + (x, y, z)` in world axes (replacing any prior sync offset and leaving rotation unchanged); for `mode == 1`, clears `IsSynchronized` with zero immediate position or rotation change [observed: probes `jippp_04_sync_position_alt_and_degradation_cond` & `jippp_05_sync_modes_rotation_and_arg4`].
  - `IsSynchronized` / `IsSynced` (`0x294D`): 0 args; returns `1` while synced, else `0` [observed: probe `jippp_04_sync_position_alt_and_degradation_cond`].
  - `GetSynchronizedChildren` / `GetSyncedChildren` (`0x294E`): 0-arg numeric-returning command (arguments and `array_var`/`string_var` assignment fail to compile in xNVSE); returned `0` on parent, child, and bare calls across all observed classic `SynchronizePosition` and `SynchronizePositionAlt` setups [observed: probes `jippp_04_sync_position_alt_and_degradation_cond` & `jippp_06_compile_arity_matrix`].
  - `UpdateNifBlock` / `ReloadNifBlock` (`0x2951`): 1..=3 args (`blockName [pcModel] [flags]`); partial — checks `blockName` (including sparse paths and `pcModel`) on the caller's published tree and replays pending runtime nodes, returning `0` (observed not to revert modified NIF scale `1.50` or translation `12.00`) [observed: probes `jippp_03_sparse_nif_paths_and_translation_modes` & `jippp_06_compile_arity_matrix`; hypothesis: `pcModel` follows JIP 1=3rd/2=1st convention and `flags` semantics remain unobserved]; full per-block NIF mesh reload remains a follow-up.
  - `UpdatePlayerScopeModel` / `UpdatePCScope` (`0x2952`): 0 args; partial — replays pending runtime nodes on player models and returns `0` [observed: probes `jippp_03_sparse_nif_paths_and_translation_modes` & `jippp_06_compile_arity_matrix`]; dedicated scope-overlay model reload remains a follow-up.
  - `GetCalculatedWeaponDegradationCOND` (`0x2954`): 0 args; condition-callable form of `GetCalculatedWeaponDegradation` on the calling actor's equipped weapon + current ammo [observed: probes `jippp_04_sync_position_alt_and_degradation_cond` & `jippp_06_compile_arity_matrix`].
  - `EraseRuntimeNode` (mentioned on the GECK Wiki `RuntimeNodes` page) is not registered in 57.54 (`CompileScript` failed).

### Recorded short probe outputs (2026-12-28, isolated staging)

- `jippp_01_has_and_get_runtime_nodes`:
  - `GRN_EMPTY|sz=-1`; `GRN2|sz=3` (`\Bip01 SpineTestGRN=3`, `\Bip01 Spine^ParentGRN=3`, `\Bip01 Spineweapons\1handmelee\combatknife.nif=2`)
  - `HRN_DEF|ins=1|att=1|def_rhs=0|def_lhs=0|def_full=0|def_low=0|def_att=0`
  - `HRN_M0|m0_rhs=1|m0_lhs=0|m0_full=0|m0_low=0|m0_att_rhs=0|m0_att_full=0|m0_sub=0`
  - `HRN_M12|m1_full=1|m1_rhs=0|m2_full=1|m2_ins=0`
  - `HRN_SP|def=0|m0=1/0/0/0|m1=1|pl=1/0/0|pr=0/0/0` (sparse target path on base form + placed refs `PlayerRef` and placed weapon prop)
- `jippp_02_active_effects_info_flags`:
  - `FILTERS|f1=-1|f2=-1|f3=4|t0=-1|t1=4|bySrc=4|byMgef=1`; `SETFLAGS|old=14|new=6|dur=50.00|left=50.00`
- `jippp_03_sparse_nif_paths_and_translation_modes`:
  - `mhb_p=1|mhb_s=1|mhb_bad=0`; `NIF_M01|m0=10.00,20.00,30.00|m1=15.00,15.00,40.00`; `NIF_M2_SAME|dw=10.00,20.00,30.00` (exact to `0.00`u)
  - `UNB_KEEP|ret=0|sc=1.50|x=12.00`; `UPS0|res=0`
- `jippp_04_sync_position_alt_and_degradation_cond`:
  - `DEGC|dC=0.20000|dE=0.20000|dB=0.20000`; `DEG_AMMO|bad=0.20000|null=0.00000`
  - `DET_SYNCED|det0=1|detAgain=0|isAfter=0`; `F0_SET|r=0|is=0`; `MSP0_SAME|rm=0|dPos=100.0,0.0,0.0`; `MSP0_NEXT|is=0`; `UNROT_MSP1_SAME|c1d=0.0,0.0,0.0,is=0`
- `jippp_05_sync_modes_rotation_and_arg4`:
  - `SPA_SAME|r=1/1/1|c1=0.0,-89.0|c2=0.0,-88.8|c3=0.0,-86.7` (immediate same-tick jump from `px+200` to `px+0`)
  - `SPA_NEXT|c1=is1,dx4.2,dz111.4,az82.4|c2=is1,dx0.0,dz-0.0,az107.7|c3=is1,dx0.0,dz-0.0,az106.3` (`c2` `"NoSuchNodeXYZ"` and `c3` array arg3 match identically)
  - `LOADED_F1..F4/F5..F8`: all `is=1`, head pos + head rot synced; `ARG4_CHECK|dZ=0.0`; `MSP_CLASSIC_SAME|rm=0|is=0|dPos=0.0,0.0,20.0` (`+5 -> +25`)
- `jippp_06_compile_arity_matrix`:
  - `GSC_MAT|g0a=0|g1a=0|g0i!=0|g1i=0|gr1=0|gra=0|grs=0`; `UpdateNifBlock` 1..3 args ok (0/4 rejected); `UpdatePlayerScopeModel` 0 args ok (1 rejected); `ModSynchronizedPosition` 3..4 args ok (0..2/5 rejected); `SynchronizePositionAlt` 0..4 args ok (5 rejected); `GetCalculatedWeaponDegradationCOND` 0 args ok (1..2 rejected).
