# vheyes-nvse's functions (2026-11-01, #1016)

The 21 vheyes-nvse functions, built in `crates/fnv-extender/src/nvse_vheyes.rs`. Sources:
the GECK wiki export [documented: the page named], plus clean-room black-box observations
against `vheyes-nvse.dll` 2.2 (registered version `22`) alongside `jip_nvse.dll` 57.30
(`5730`) and `nvse_stewie_tweaks.dll` 10.00 (`1005`) on Fallout: New Vegas 1.4.0.525
(`040020D0`) + xNVSE 6.4.9 with the 10 canonical base masters.

## 1. The moon

| Function | NVForever |
|---|---|
| SetMoonFull, SetMoonDoom, SetMoonDoomSet `enabled` | flags kept [documented]; texture precedence when full: doom > doom set > vanilla [documented] |
| GetMoonDoomState | 2 doom, else 1 doom set, else 0 [documented] |
| SetMoonScale `scale` | a multiplier above 0; 0 or below hands the size back [documented] |
| SetMoonGrowth `base perDay max anchor` | the scale `base × perDay^(days − anchor)`, at most `max`, never below `base` [documented] |
| SetMoonShadowMult `mult [always]` | kept [documented] |
| SetMoonFade `duration doomSet doomTex full` | the three flags change at the midpoint; a call while one runs is ignored [documented]; real seconds, menus included [hypothesis] |
| GetMoonAngle | what the engine's sky tells (`Game::set_moon_angle`), 0 before [documented: 0 with no sky; follow-up: the sky does not tell yet] |

The engine's sky reads the look through `Game::moon_look(days)` (flags, scale, the fade's
alpha) — follow-up: not wired yet.

## 2. Reference 3D refresh

NVForever loads a reference's 3D without the original's background clone queue
[decision]: GetRefCloneQueueCount reads 0 and IsRefMidClone 0 (the "settled" answers).

| Function | NVForever |
|---|---|
| DetachRef3D | 1 for a placed reference other than the player: its scene mirror forgotten; else 0 [documented] |
| QueueRef3D | 1: the reference waits for the engine's rebuild (`Game::take_rebuild_3d`); 0 for the player or no reference [documented] |
| StampRef | the reference's stamp is its base's model path now; 1, or 0 with no model path [documented] |
| QueueRefClone | 0 when the stamp matches, 1 when the path changed; first touch stamps and gives 0 [documented]; a reference with no model path 0 [hypothesis] |
| QueueRefCloneHard | as QueueRefClone, but an unstamped reference gives 1 and is not stamped [documented] |
| DeferRefUpdate3D `[stampFlag]` | 1 registered (0 for the player, no reference, or a full list of 4096 [hypothesis: the size]); the next frame each still valid reference is rebuilt and, with the flag, stamped [documented] |
| ClearRefStamps | every stamp and the waiting list wiped; 1 [documented] |
| ArmQueuedConsoleCommand `[delayTicks]` | 1; `delayTicks` (2) frames later the lines (up to 8) of `Data\Config\vheyes-nvse\QueuedCommand.txt` run as console lines, once [documented]; the file is read when they run, NVForever's layer first (`crate::mod_files`) |

## 3. Stored ammunition

`GetStoredAmmoRounds` (alias `GetStoredClip`) and `GetStoredAmmoType` (live-observed
short alias `GetStoredAmmo`, plus wiki alias `GetStoredAmmoForm`) read Stewie's Tweaks
`bRememberWeaponAmmos` stored clip rounds and ammo form on a player weapon inventory
reference, returning `-1` and `0` when disabled, on unprefixed `SetGameMainLoopCallback`
(`PlayerREF`) calls, on explicit `Player`/NPC/door references, on NPC weapon inventory
references, or before a weapon has been equipped [observed: 2026-12-29,
`tools/capture/nvse/catalogs/vheyes_stored_ammo_20261229.json`,
`vh_sa_01_stored_ammo_lifecycle`; true absent-subject (`GetSelf == 0`) behavior remains
unverified]. NVForever records per-weapon `(ammo, rounds)` in `vheyes.stored_ammo` on
first player `EquipItem` when `bRememberWeaponAmmos` is enabled (explicit host override
via `Game::set_remember_weapon_ammos` takes precedence over Stewie INI files), picking
the first carried compatible ammo and `min(clip_size, carried)` when no runtime clip
state exists yet, preserving any existing stored entry on re-equip, persisting across
`UnequipItem`, and clearing when the player no longer carries the weapon
[design/partial: `nvf-play` live reload/ammo-switch sync is not wired yet].

With `bRememberWeaponAmmos = 1`:

```text
PROBE|vh_sa_01_stored_ammo_lifecycle|bare=-1,-1,z=1,1|non=-1,-1,-1|pre=-1,z=1
PROBE|vh_sa_01b_equipped|ir=12,12,z=0,0,id=00004241,00004241|doc=-1,z=1
PROBE|vh_sa_01c_unequipped|ir=12,12,z=0,0,id=00004241,00004241|pl=-1,z=1
```

With `bRememberWeaponAmmos = 0`:

```text
PROBE|vh_sa_01_stored_ammo_lifecycle|bare=-1,-1,z=1,1|non=-1,-1,-1|pre=-1,z=1
PROBE|vh_sa_01b_equipped|ir=-1,-1,z=1,1,id=00000014,00000014|doc=-1,z=1
PROBE|vh_sa_01c_unequipped|ir=-1,-1,z=1,1,id=00000014,00000014|pl=-1,z=1
```

The sky does not yet read `moon_look` or tell the angle. The renderer drains
`take_rebuild_3d` (see [reference model refresh](update3d.md)). Each frame,
nvf-play's combat takes `take_allow_attack` and its script frame takes
`take_clamp_requests` (#9198). The three engine
queues of these batches (`take_rebuild_3d`, `take_clamp_requests`, `take_allow_attack`)
hold a reference once however often it is asked for, and at most `QUEUE_LIMIT` (1,024),
the oldest going first, so a script asking every frame cannot grow them
(`nvse_vheyes::queue_once`) [decision].

The moon fade's clock is the same real-seconds clock as CacheUI's typewriter (frame
lengths added up, `Game::time_real`); a zero fade changes the looks at once without
running the rest of the frame's work (the deferred 3D flush, the queued console lines)
[decision].
