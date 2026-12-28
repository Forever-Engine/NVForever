//! JIP PP LN's functions (#1019): the runtime node lists (AttachFormModel,
//! CopyRuntimeNodes, ClearRuntimeNodes, HasRuntimeNode), the active effects as arrays,
//! a weapon's wear per shot, a control's code, ClampToGround and RefreshInventoryWeight
//! [documented: each page in the wiki export; docs/spec-notes/ext-jippp.md]. JIP PP LN
//! is not installed in the probe game (its jip_nvse.dll is JIP LN's), so nothing here is
//! observed.

use crate::traits::*;
use fnv_game::game::{Game, RunCtx};
use fnv_script::vm::{ArrayKind, XKey, XVal};
use fnv_sim::FormId;
// This module's state in `Game` is defined in `fnv_game::ext_state` (#9648).
pub use fnv_game::ext_state::nvse_jippp::{JipppState, RuntimeNode};
pub(crate) use fnv_game::ext_state::nvse_jippp::added_name;

fn form(args: &[XVal], k: usize) -> Option<FormId> {
    match args.get(k)? {
        XVal::Ref(0) => None,
        XVal::Ref(r) => Some(FormId(*r)),
        XVal::Num(x) if *x >= 1.0 && x.fract() == 0.0 => Some(FormId(*x as u32)),
        _ => None,
    }
}

fn num(args: &[XVal], k: usize, dflt: f64) -> f64 {
    match args.get(k) {
        Some(XVal::Num(x)) => *x,
        _ => dflt,
    }
}

fn text(args: &[XVal], k: usize) -> String {
    match args.get(k) {
        Some(XVal::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

/// What this module adds to `Game`.
pub trait NvseJipppGame {
    fn take_clamp_requests(&mut self) -> Vec<FormId>;
}

impl NvseJipppGame for Game<'_> {
    /// The engine takes the references ClampToGround asked to drop to the floor.
    fn take_clamp_requests(&mut self) -> Vec<FormId> {
        std::mem::take(&mut self.jippp.clamp)
    }
}

/// An InsertNode or AttachModel call into the form's runtime node list: modes 1 and 3
/// add, 0 and 2 remove [documented: AttachFormModel's addOrRemove table, which the pages
/// of the three share]. Called from `fnv_game::nif_blocks`.
pub(crate) fn record(g: &mut Game, f: FormId, attached: bool, spec: &str, mode: f64) {
    if spec.is_empty() {
        return;
    }
    let list = g.jippp.nodes.entry(f).or_default();
    let add = mode as i64 & 1 == 1;
    list.retain(|n| !(n.attached == attached && n.spec == spec));
    if add {
        list.push(RuntimeNode { attached, spec: spec.to_string(), plugin: g.other.plugin.clone() });
    }
}

/// An active effect's Form filter class [documented: GetActiveEffectsInfo's Effect
/// Filter Types]: 1 object effects (ENCH), 2 actor effects (SPEL), 3 ingestibles (ALCH).
fn effect_class(g: &Game, source: FormId) -> i64 {
    match g.data.sigs.get(&source).map(|s| &s[..]) {
        Some(b"ENCH") => 1,
        Some(b"SPEL") => 2,
        Some(b"ALCH") => 3,
        _ => 0,
    }
}

/// Health points a weapon loses for one shot with that ammunition: the record's Damage
/// to Weapon Mult when its override flag is set, else fDamageToWeaponValue, then the
/// ammunition's Weapon Condition Mod effects in order [documented:
/// GetCalculatedWeaponDegradation, "If a weapon has a 'damage to weapon' override, this
/// will also be factored"; the rule is fnv_combat::condition::weapon_wear's,
/// docs/spec-notes/combat-rules.md §17].
fn weapon_degradation(g: &Game, weapon: FormId, ammo: Option<FormId>) -> f64 {
    let n = |f: FormId, sub: &str, path: &str| match crate::nvse::record_value(g, f, sub, path) {
        Some(XVal::Num(x)) => Some(x),
        _ => None,
    };
    let flags2 = n(weapon, "DNAM", "flags2").unwrap_or(0.0) as u64;
    let mut v = if flags2 & (1 << 7) != 0 {
        n(weapon, "DNAM", "override_damage_to_weapon_mult").unwrap_or(0.0)
    } else {
        g.world.setting_f32("fDamageToWeaponValue").map_or(0.0, f64::from)
    };
    // AddAmmoEffect's, RemoveAmmoEffect's, and live AMEF trait changes first
    // (`crate::nvse_jip7`), type 4 = Weapon Condition Mod.
    if let Some(a) = ammo {
        v = g.apply_ammo_effects_value(a, 4, v);
    }
    crate::nvse::record_float(v.max(0.0))
}

/// An extender call made by a script of `plugin` (lower case, e.g. "mymod.esp"): the
/// runtime node lists keep and clear entries by the calling plugin, which a query or the
/// console does not have. For tests and for callers that know their plugin.
pub fn call_as(g: &mut Game, plugin: &str, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    g.other.plugin = plugin.to_ascii_lowercase();
    let r = crate::nvse::call(g, &RunCtx::default(), &name.to_ascii_lowercase(), subject, args);
    g.other.plugin.clear();
    r
}

/// Split a runtime node `spec` into `(target, what)`. For `AttachModel` entries without
/// `|`, target is empty and `what` is the trimmed model path.
fn split_runtime_spec(spec: &str, attached: bool) -> Option<(&str, &str)> {
    match spec.split_once('|') {
        Some((t, w)) if !w.trim().is_empty() => Some((t.trim(), w.trim())),
        None if attached && !spec.trim().is_empty() => Some(("", spec.trim())),
        _ => None,
    }
}

/// Apply one `RuntimeNode` entry to live drawn models / equipped-weapon replay (`mode`:
/// `0`/`2` detach, `1`/`3` attach).
fn apply_runtime_node(g: &mut Game, target_form: FormId, node: &RuntimeNode, mode: u8) {
    let Some((target, what)) = split_runtime_spec(&node.spec, node.attached) else { return };
    if node.attached {
        g.apply_runtime_attachment(target_form, target, what, mode);
    } else if (mode & 1) == 1 {
        g.replay_runtime_insert(target_form, target, what);
    } else {
        g.remove_runtime_insert(target_form, what);
    }
}

/// The functions of this file; `None` for any other name.
pub(crate) fn call(g: &mut Game, ctx: &RunCtx, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    let zero = XVal::Num(0.0);
    let v = match name {
        // `target toAttach mode "node|suffix"`: the form's model (with its own runtime
        // nodes) under the target's node, its root without one; modes 1 and 3 attach, 0
        // and 2 remove, 2 and 3 at once on a drawn reference [documented: AttachFormModel].
        // 1 on success: the form has a model (attaching or removing) [observed: jipppln].
        // Passes `[*suffix*]model` into `Game::apply_runtime_attachment` so engine block
        // names receive the suffix and modes 0/2 detach drawn models cleanly.
        "attachformmodel" => {
            let (Some(target), Some(src)) = (form(args, 0), form(args, 1)) else { return Some(Ok(zero)) };
            let mode = num(args, 2, 0.0) as i64;
            let mode_u8 = mode.clamp(0, 3) as u8;
            let spec = text(args, 3);
            let (node, suffix) = match spec.split_once('|') {
                Some((n, s)) => (n.to_string(), s.trim_matches('*').chars().take(15).collect::<String>()),
                None => (spec.clone(), String::new()),
            };
            let Some(model) = fnv_game::nif_blocks::model_of(g, src) else { return Some(Ok(zero)) };
            let model_with_suffix = if suffix.is_empty() { model.clone() } else { format!("*{suffix}*{model}") };
            // Canonical runtime-node entry includes `*suffix*` so two suffix variants on
            // the same target do not collide and replay/copy/clear preserve suffix identity.
            let entry = format!("{node}|{model_with_suffix}");
            let list = g.jippp.nodes.entry(target).or_default();
            list.retain(|n| !(n.attached && n.spec == entry));
            // A remove succeeds for a form with a model whether or not the entry was
            // there [observed: jipppln, a second remove gives 1 again].
            if mode & 1 == 0 {
                g.apply_runtime_attachment(target, &node, &model_with_suffix, mode_u8);
                return Some(Ok(XVal::Num(1.0)));
            }
            let plugin = g.other.plugin.clone();
            list.push(RuntimeNode { attached: true, spec: entry, plugin: plugin.clone() });
            let extra: Vec<RuntimeNode> = g.jippp.nodes.get(&src).cloned().unwrap_or_default();
            let mut added_extra = Vec::new();
            {
                let list = g.jippp.nodes.entry(target).or_default();
                for mut n in extra {
                    if !suffix.is_empty() {
                        if n.attached {
                            if let Some((t, w)) = split_runtime_spec(&n.spec, true) {
                                // Compose inner + outer suffix cleanly so `attach_spec`
                                // never sees nested `*Outer**Inner*path` prefixes.
                                let (inner, path) = match w.strip_prefix('*').and_then(|rest| rest.split_once('*')) {
                                    Some((i, p)) => (i, p),
                                    None => ("", w),
                                };
                                let combined: String = format!("{inner}{suffix}").chars().take(15).collect();
                                n.spec = format!("{t}|*{combined}*{path}");
                            }
                        } else {
                            n.spec = format!("{}*{suffix}*", n.spec);
                        }
                    }
                    n.plugin.clone_from(&plugin);
                    if !list.contains(&n) {
                        added_extra.push(n.clone());
                        list.push(n);
                    }
                }
            }
            g.apply_runtime_attachment(target, &node, &model_with_suffix, mode_u8);
            for n in &added_extra {
                apply_runtime_node(g, target, n, mode_u8);
            }
            XVal::Num(1.0)
        }
        // `to from [mode]`: 0 replaces the target's list with a copy of the source's, 1
        // appends it; 1 on success [documented: CopyRuntimeNodes; hypothesis: success is
        // both forms being valid, an empty source too]. Replays copied entries onto drawn
        // targets and equipped weapons (and detaches replaced entries on mode 0).
        "copyruntimenodes" => {
            let (Some(to), Some(from)) = (form(args, 0), form(args, 1)) else { return Some(Ok(zero)) };
            // A script of no plugin (the console, a runtime-compiled script) copies
            // nothing: 0 [observed: jipppln, from the probe's own runtime-compiled script;
            // hypothesis: the reason, as ClearRuntimeNodes's].
            if g.other.plugin.is_empty() {
                return Some(Ok(zero));
            }
            if !g.data.sigs.contains_key(&to) && fnv_game::functions::base_of(g, to).is_none() {
                return Some(Ok(zero));
            }
            let src = g.jippp.nodes.get(&from).cloned().unwrap_or_default();
            let replace = num(args, 2, 0.0) as i64 != 1;
            let removed: Vec<RuntimeNode> = if replace {
                let list = g.jippp.nodes.entry(to).or_default();
                std::mem::take(list)
            } else {
                Vec::new()
            };
            g.jippp.nodes.entry(to).or_default().extend(src.iter().cloned());
            for old in &removed {
                apply_runtime_node(g, to, old, 2);
            }
            for copied in &src {
                apply_runtime_node(g, to, copied, 1);
            }
            XVal::Num(1.0)
        }
        // `object`: the calling plugin's entries dropped, other plugins' kept; the number
        // dropped [documented: ClearRuntimeNodes, "if ClearRuntimeNodes … > 0"]. On a
        // drawn reference or equipped weapon, both inserted nodes and attached models go
        // at once (see docs/spec-notes/ext-jippp.md §1).
        "clearruntimenodes" => {
            let Some(f) = form(args, 0) else { return Some(Ok(zero)) };
            let plugin = g.other.plugin.clone();
            // A script of no plugin owns no entries: 0, nothing cleared [observed:
            // jipppln, after the probe's own InsertNode; hypothesis: the entries count as
            // no mod's].
            if plugin.is_empty() {
                return Some(Ok(zero));
            }
            let list = g.jippp.nodes.entry(f).or_default();
            let gone: Vec<RuntimeNode> = list.iter().filter(|n| n.plugin == plugin).cloned().collect();
            list.retain(|n| n.plugin != plugin);
            for n in &gone {
                apply_runtime_node(g, f, n, 2);
            }
            XVal::Num(gone.len() as f64)
        }
        // `object query [mode]`: 2 an AttachModel entry, 1 an InsertNode entry, of exactly
        // that spec (case-sensitive); 0 (default) matches an inserted node's name (the RHS
        // after `|`, stripping optional `^`, exact case) [documented: HasRuntimeNode;
        // observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54, probes r6 & hrn0:
        // m1=1/m1L=0, att_full2=1, ins_rhs0=1, ins_full0=0, att_lhs0=0, att_rhs0=0].
        "hasruntimenode" => {
            let Some(f) = form(args, 0) else { return Some(Ok(zero)) };
            let q = text(args, 1);
            let mode = num(args, 2, 0.0) as i64;
            let list = g.jippp.nodes.get(&f).map(Vec::as_slice).unwrap_or(&[]);
            let found = match mode {
                2 => list.iter().any(|n| n.attached && n.spec == q),
                1 => list.iter().any(|n| !n.attached && n.spec == q),
                _ => !q.is_empty() && list.iter().any(|n| !n.attached && added_name(&n.spec).is_some_and(|nm| nm.contains(&q))),
            };
            XVal::Num(f64::from(u8::from(found)))
        }
        // `[filter] [temp]`: each active effect on the calling actor as a string map
        // [documented: GetActiveEffectsInfo's entries and filters]. Flags read 0 and a
        // permanent effect's TimeLeft and Duration 0 (see docs/spec-notes/ext-jippp.md §2).
        "getactiveeffectsinfo" => {
            let a = subject.unwrap_or(FormId::PLAYER_REF);
            let (class, by_form) = match args.first() {
                Some(XVal::Ref(r)) if *r != 0 => (0, Some(FormId(*r))),
                Some(XVal::Num(x)) if *x > 3.0 => (0, Some(FormId(*x as u32))),
                Some(XVal::Num(x)) => (*x as i64, None),
                _ => (0, None),
            };
            let temp = num(args, 1, 2.0) as i64;
            let rows: Vec<fnv_game::game::ActiveEffect> = g
                .effects
                .iter()
                .filter(|e| e.target == a)
                .filter(|e| class == 0 || effect_class(g, e.source) == class)
                .filter(|e| by_form.is_none_or(|f| e.effect == f || e.source == f))
                .filter(|e| {
                    let permanent = e.permanent || e.worn.is_some();
                    match temp {
                        0 => permanent,
                        1 => !permanent,
                        _ => true,
                    }
                })
                .cloned()
                .collect();
            let mut out = Vec::new();
            for (i, e) in rows.iter().enumerate() {
                let permanent = e.permanent || e.worn.is_some();
                let (left, dur) = if permanent { (0.0, 0.0) } else { ((e.duration - e.elapsed).max(0.0), e.duration) };
                let m = vec![
                    (XKey::Str("Form".into()), XVal::Ref(e.source.0)),
                    (XKey::Str("BaseEffect".into()), XVal::Ref(e.effect.0)),
                    (XKey::Str("Caster".into()), XVal::Ref(e.caster.map_or(0, |c| c.0))),
                    (XKey::Str("MetaData".into()), XVal::Num(f64::from(e.id))),
                    (XKey::Str("Magnitude".into()), XVal::Num(f64::from(e.magnitude))),
                    (XKey::Str("TimeLeft".into()), XVal::Num(left)),
                    (XKey::Str("Duration".into()), XVal::Num(dur)),
                    (XKey::Str("Flags".into()), XVal::Num(f64::from(e.flags))),
                ];
                out.push((XKey::Num(i as f64), XVal::Array(g.ext.new_array(ArrayKind::StringMap, m))));
            }
            // No effect to list gives no array [observed: jipppln, ar_Size −1].
            if out.is_empty() {
                return Some(Ok(XVal::Array(0)));
            }
            XVal::Array(g.ext.new_array(ArrayKind::List, out))
        }
        // `array`: GetActiveEffectsInfo's maps written back by MetaData: Magnitude,
        // TimeLeft (at most the duration) and Duration [documented: SetActiveEffectsInfo;
        // the read-only entries are not read]. A per-second change scales with the
        // magnitude (see docs/spec-notes/ext-jippp.md §2; follow-up).
        "setactiveeffectsinfo" => {
            let a = subject.unwrap_or(FormId::PLAYER_REF);
            let Some(XVal::Array(id)) = args.first() else { return Some(Ok(zero)) };
            let rows: Vec<XVal> = g.ext.array(*id).map(|ar| ar.entries.iter().map(|(_, v)| v.clone()).collect()).unwrap_or_default();
            for row in rows {
                let XVal::Array(rid) = row else { continue };
                let Some(m) = g.ext.array(rid) else { continue };
                let get = |k: &str| match m.get(&XKey::Str(k.into())) {
                    Some(XVal::Num(x)) => Some(*x),
                    _ => None,
                };
                let (Some(meta), mag, left, dur, fl) = (get("MetaData"), get("Magnitude"), get("TimeLeft"), get("Duration"), get("Flags")) else { continue };
                let Some(e) = g.effects.iter_mut().find(|e| e.target == a && f64::from(e.id) == meta) else { continue };
                if let Some(mag) = mag {
                    let new = mag.round().max(0.0) as u32;
                    if let Some(c) = e.change.as_mut().filter(|c| c.kind == fnv_game::aid::ChangeKind::PerSecond) {
                        if e.magnitude > 0 {
                            c.amount *= f64::from(new) / f64::from(e.magnitude);
                        }
                    }
                    e.magnitude = new;
                }
                if !e.permanent && !e.teardown_reserved() {
                    if let Some(d) = dur {
                        e.duration = d.max(0.0);
                    }
                    if let Some(l) = left {
                        e.elapsed = e.duration - l.clamp(0.0, e.duration);
                    }
                }
                if let Some(fl) = fl {
                    e.flags = fl.round().clamp(0.0, f64::from(u32::MAX)) as u32;
                }
            }
            zero
        }
        // `[weapon] [ammo]` on an actor: explicit weapon (must be WEAP, else 0), else
        // equipped weapon when omitted; explicit ammo (must be valid AMMO when passed,
        // else 0), else ammo in use / weapon NAM0 default [documented:
        // GetCalculatedWeaponDegradation; observed: 2026-12-28 JIP PP LN 57.54 probe r6:
        // `w_noammo=0.20000`, `w_ammo=0.20000`, explicit null ammo `w_jsp=0.00000`,
        // `shotgun=0.20000`].
        "getcalculatedweapondegradation" => {
            let a = subject.unwrap_or(FormId::PLAYER_REF);
            let w = if args.first().is_some() {
                let Some(w) = form(args, 0)
                    .map(|w| fnv_game::functions::base_of(g, w).unwrap_or(w))
                    .filter(|w| g.data.sigs.get(w).is_some_and(|s| s == b"WEAP"))
                else {
                    return Some(Ok(zero));
                };
                w
            } else {
                let Some(w) = fnv_game::functions::items::equipped_weapon(g, a) else {
                    return Some(Ok(zero));
                };
                w
            };
            let ammo = if args.get(1).is_some() {
                let Some(am) = form(args, 1)
                    .map(|am| fnv_game::functions::base_of(g, am).unwrap_or(am))
                    .filter(|am| g.data.sigs.get(am).is_some_and(|s| s == b"AMMO"))
                else {
                    return Some(Ok(zero));
                };
                Some(am)
            } else {
                (args.first().is_none()).then(|| g.ammo_in_use(a)).flatten().or_else(|| match crate::nvse::record_value(g, w, "NAM0", "") {
                    Some(XVal::Ref(r)) if r != 0 => Some(FormId(r)),
                    _ => None,
                })
            };
            XVal::Num(weapon_degradation(g, w, ammo))
        }
        // `control type`: 0 its key, 1 its mouse button (as GetControl gives it, 256 + n)
        // [documented: GetControlCodeByID's Control Types; hypothesis: the mouse code's
        // form]; 2 and 3 (controller, joystick) unbound, NVForever binds no pad to the
        // controls [decision].
        "getcontrolcodebyid" => {
            let ty = num(args, 1, 0.0) as i64;
            if !(0..=1).contains(&ty) {
                return Some(Ok(XVal::Num(fnv_game::script_input::UNBOUND)));
            }
            let r = crate::nvse::call(g, ctx, "getcontrol", subject, &[args.first().cloned().unwrap_or(XVal::Num(-1.0)), XVal::Num(ty as f64)]);
            // A control with no key reads 255 [observed: jipppln, Attack's key]; no mouse
            // button stays −1 [observed].
            if ty == 0 {
                if let Some(Ok(XVal::Num(x))) = r {
                    if x < 0.0 {
                        return Some(Ok(XVal::Num(255.0)));
                    }
                }
            }
            return r;
        }
        // The engine drops the reference to the floor beneath it [documented:
        // ClampToGround]: the game knows no ground, so the call waits for the engine
        // (`Game::take_clamp_requests`, taken by nvf-play `script::apply_clamps`).
        "clamptoground" => {
            // A base form as the calling object stops the script [observed: jipppln
            // clamp.base, "script call failed"]: worded as the VM's NoReference, which
            // stops non-strict runs too. A weapon is its own base (`base_of`), so the
            // base must differ from the form.
            let Some(r) = subject.filter(|&r| fnv_game::functions::base_of(g, r).is_some_and(|b| b != r)) else {
                return Some(Err(fnv_script::vm::VmError::NoReference(name.to_string()).to_string()));
            };
            crate::nvse_vheyes::queue_once(&mut g.jippp.clamp, r);
            zero
        }
        // [decision: NVForever reckons the carried weight afresh at each read
        // (`World::carried_weight`), so there is nothing to refresh].
        "refreshinventoryweight" => zero,
        // `form`: StringMap of runtime node entries (`"\\<target><what>"` -> `3` for
        // InsertNode, `2` for AttachModel), or `ar_Null` when none [observed: 2026-12-28
        // FNV 1.4.0.525 + JIP PP LN 57.54, probe r2: `GRN_EMPTY|sz=-1`,
        // `GRN2_KV|k=\Bip01 SpineTestGRN|v=3`, `k=\Bip01 Spine^ParentGRN|v=3`,
        // `k=\Bip01 Spineweapons\1handmelee\combatknife.nif|v=2`].
        "getruntimenodes" => {
            let Some(f) = form(args, 0) else { return Some(Ok(XVal::Array(0))) };
            let Some(list) = g.jippp.nodes.get(&f).filter(|l| !l.is_empty()) else {
                return Some(Ok(XVal::Array(0)));
            };
            let mut entries = Vec::with_capacity(list.len());
            for n in list {
                let key = match split_runtime_spec(&n.spec, n.attached) {
                    Some((target, what)) => format!("\\{target}{what}"),
                    None => format!("\\{}", n.spec),
                };
                let kind = if n.attached { 2.0 } else { 3.0 };
                entries.push((XKey::Str(key), XVal::Num(kind)));
            }
            XVal::Array(g.ext.new_array(ArrayKind::StringMap, entries))
        }
        // `child.SynchronizePositionAlt [flags] [targetRef] [nodeName] [zOffset]`:
        // 0 args or flags == 0 or missing target detaches and returns 0; non-zero flags
        // with a valid target registers the sync and returns 1 [observed: 2026-12-28
        // FNV 1.4.0.525 + JIP PP LN 57.54, probe r6: `SPA_1|r=1|isO=1`, `SPA_F0|r=0|isO=0`].
        "synchronizepositionalt" | "syncposalt" => {
            let Some(r) = subject else { return Some(Ok(zero)) };
            let flags = num(args, 0, 0.0) as i64;
            let Some(target) = (flags != 0).then(|| form(args, 1)).flatten() else {
                g.other.jip13.syncs.remove(&r);
                return Some(Ok(zero));
            };
            let node = text(args, 2);
            let node = if node.is_empty() { "Scene Root".to_string() } else { node };
            let z = num(args, 3, 0.0) as f32;
            g.other.jip13.syncs.insert(
                r,
                fnv_game::ext_state::nvse_jip13::Sync {
                    target,
                    node,
                    rotation: (flags & 2) != 0,
                    z_world: z,
                    local_offset: [0.0; 3],
                },
            );
            XVal::Num(1.0)
        }
        // `child.ModSynchronizedPosition x y z [flags]`: updates the synced child's 3D
        // local offset and moves it immediately relative to the synced node [observed:
        // 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54, probe r5 `T5_AFTER_MSP`].
        "modsynchronizedposition" | "modsyncedpos" => {
            let Some(r) = subject else { return Some(Ok(zero)) };
            let offset = [num(args, 0, 0.0) as f32, num(args, 1, 0.0) as f32, num(args, 2, 0.0) as f32];
            let Some(sync) = g.other.jip13.syncs.get_mut(&r) else { return Some(Ok(zero)) };
            sync.local_offset = offset;
            if args.get(3).is_some() {
                sync.rotation = (num(args, 3, 0.0) as i64 & 1) != 0;
            }
            let snap = sync.clone();
            g.apply_sync(r, &snap);
            zero
        }
        // `ref.IsSynchronized`: 1 while `ref` is synced to a target, else 0 [observed:
        // 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54, probe r2 `SYNC2_0/1/2` & r6 `SPA_1`].
        "issynchronized" | "issynced" => {
            let synced = subject.is_some_and(|r| g.other.jip13.syncs.contains_key(&r));
            XVal::Num(f64::from(u8::from(synced)))
        }
        // `parent.GetSynchronizedChildren`: list of child references synced to `parent`,
        // or `ar_Null` when none [design: backed by `Jip13State::syncs`].
        "getsynchronizedchildren" | "getsyncedchildren" => {
            let Some(parent) = subject else { return Some(Ok(XVal::Array(0))) };
            let children: Vec<(XKey, XVal)> = g
                .other
                .jip13
                .syncs
                .iter()
                .filter(|(_, s)| s.target == parent)
                .enumerate()
                .map(|(i, (child, _))| (XKey::Num(i as f64), XVal::Ref(child.0)))
                .collect();
            if children.is_empty() {
                return Some(Ok(XVal::Array(0)));
            }
            XVal::Array(g.ext.new_array(ArrayKind::List, children))
        }
        // `ref.UpdateNifBlock blockName [pcModel] [flags]`: partial — checks `blockName`
        // (including sparse paths and `pcModel`) on the caller's published tree and replays
        // pending runtime nodes; full NIF block mesh reload is not yet wired [observed:
        // 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54, probe r2 `UNB1/2|res=0`].
        "updatenifblock" | "reloadnifblock" => {
            let block = text(args, 0);
            let pc_model = num(args, 1, 0.0) as i64;
            if let Some(r) = subject {
                if g.has_scene_block(r, &block, pc_model) {
                    g.insert_runtime_nodes();
                }
            }
            zero
        }
        // `UpdatePlayerScopeModel`: partial — 0 args; replays pending runtime nodes on
        // player models; dedicated scope-overlay model reload is not yet wired [observed:
        // 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54, probe r2 `UPS0|res=0`].
        "updateplayerscopemodel" | "updatepcscope" => {
            g.insert_runtime_nodes();
            zero
        }
        // `actor.GetCalculatedWeaponDegradationCOND`: 0-arg condition-callable form of
        // `GetCalculatedWeaponDegradation` for the actor's equipped weapon and current
        // ammo [observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54, probe r1
        // `DEGC_0|d=0.20000`].
        "getcalculatedweapondegradationcond" => {
            return call(g, ctx, "getcalculatedweapondegradation", subject, &[]);
        }
        _ => return None,
    };
    Some(Ok(v))
}
