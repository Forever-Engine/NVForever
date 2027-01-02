# Peripheral POV Quality Optimization (`[design]`)

Opt-in, smoothly tapered peripheral / columnar shading optimization for ultrawide (`21:9`, `32:9`)
and high-FOV displays. **Off by default** — when `peripheral-quality` is `Off`, or when the
viewport aspect ratio is below `peripheral-min-aspect` (except `imagespace_uniform` emitting
diagnostic mode `5.0` when `Debug > Peripheral quality zone guide` is enabled so the overlay can
show the aspect-gated full-quality state), every GPU uniform is exact `Vec4::ZERO` and every
shader takes its untouched vanilla path bit-for-bit.

## 1. Motivation

On `21:9` (`3440x1440`) and `32:9` (`5120x1440`) displays, 35–55% of shaded pixels lie in the far
left and right wings that sit in the player's peripheral vision, yet heavy raymarched passes
(volumetric clouds, volumetric air-light froxels, GTAO/macro sky visibility/sun contact shadows,
SSGI, and wide post-processing filters) spend the same sample budget on the far edges as on the
centre combat/crosshair region.

## 2. Falloff Geometry & Aspect Gating

All GPU passes share one compact `vec4<f32>` uniform layout:

| Channel | Meaning |
| --- | --- |
| `x` | `inner` — half-width / radius in NDC `[0.35, 0.85]` guaranteed at 100% quality |
| `y` | `outer = inner + falloff` — end of the smooth transition band (`falloff` in `[0.05, 0.45]`) |
| `z` | Subsystem target scale in `[0.25, 1.0]` (or `1.0` enable flag for post-FX) |
| `w` | Mode code: `0.0` off, `1.0` Columnar, `2.0` Radial (`imagespace.wesl` adds `+2.0` for the debug overlay, and `5.0` for aspect-gated debug overlay) |

### Columnar vs. Radial vs. Auto

- **Columnar (`w = 1.0`)**: distance `d = abs(ndc.x)`. Keeps the full central vertical column from
  floor to zenith at 100% sharpness while trimming only the left and right horizontal wings. Built
  specifically for `21:9` and `32:9` displays.
- **Radial (`w = 2.0`)**: distance `d = length(ndc)`. Elliptical foveated distance from screen
  centre, suited to high-FOV `16:9` / `16:10` screens.
- **Auto (default)**: resolves to `Columnar` when viewport `aspect >= 1.95` (`2:1`, `21:9`, `32:9`)
  and `Radial` below.

### Smooth Hermite Transition

Every consumer computes the peripheral factor with cubic Hermite `smoothstep(inner, outer, d)`:
- `d <= inner`: `pf = 0.0` (100% full quality, untouched math)
- `inner < d < outer`: smooth `C¹` ramp (`3t² - 2t³`) — zero hard seams across clouds or fog
- `d >= outer`: `pf = 1.0` (target peripheral scale)

### Minimum Aspect Ratio Gate

`peripheral-min-aspect` gates activation on the live camera projection / render aspect ratio:
- `Always` (`>= 0.0`)
- `Widescreen (16:9+)` (`>= 1.70`)
- `Ultrawide (21:9+)` (`>= 1.95`, default — auto-arms on `21:9` / `32:9` without affecting `16:9`)
- `Super-Ultrawide (32:9+)` (`>= 3.00`)

## 3. Presets & Custom Promotion

`peripheral-quality` offers `Off`, `Subtle`, `Balanced`, `Aggressive`, and `Custom`:

| Preset | Inner Zone | Transition Width | Cloud March | Volumetric Light | AO & Bounce | Post-FX |
| --- | --- | --- | --- | --- | --- | --- |
| `Subtle` | `65%` | `20%` | `70%` | `75%` | `70%` | On |
| `Balanced` | `55%` | `20%` | `50%` | `50%` | `50%` | On |
| `Aggressive` | `40%` | `15%` | `30%` | `25%` | `30%` | On |

Selecting a preset populates these rows while keeping the player's chosen falloff shape, minimum
aspect ratio, and debug zone guide state. Editing any tuning row while on a preset automatically
promotes `peripheral-quality` to `Custom`. All sub-rows grey out via `NEEDS_CHOICE` while
`peripheral-quality` is `Off`.

## 4. Wired GPU Consumers (Zero Brightness Shift)

1. **Volumetric Clouds (`medium.rs`, `medium_trace.wesl`, `cloud_archetype_march.wesl`)**:
   - Physical archetype march scales `steps` (floor `16`) and iteration cap (floor `40`) by
     `periph_scale`; `base_dt = span / f32(steps)` automatically lengthens each step so Beer-Lambert
     optical depth `exp(-sigma * dt)` integrates to the same cloud opacity across the boundary.
   - Enhanced refined march scales `vol.march.x` and `vol.profile.z` by `1 / eff` and `vol.reach.w`
     by `eff` (floor `16`).
2. **Volumetric Air Light (`medium_air_grid.rs`, `medium_air_grid.wesl`)**:
   - Scales per-froxel visibility sample count `count` from `air_samples()` down to `[1, base]` in
     peripheral froxel columns. Because `air_stratum_end(s, count, z0, z1)` partitions the full
     slice `[z0, z1]`, integrated fog brightness remains continuous across columns.
3. **SSAO / GTAO, Architectural Sky Visibility, Sun Contact Shadows, and SSGI (`ssao.rs`, `ssao.wesl`, `ssgi.rs`, `ssgi.wesl`)**:
   - Splits `periph_scale` across slice count and per-slice step count (`sqrt(periph_scale)`) so
     total sample count scales linearly with the slider (`slices * steps ≈ base * scale`).
   - GTAO, macro sky visibility, and SSGI divide by their per-slice `unblocked` integral, keeping
     open-surface brightness invariant. Sun contact shadows scale `contact_steps` (floor `4`) with
     proportional `hit_weight` compensation.
4. **Post-Processing (`post.rs`, `post.wesl`, `imagespace.rs`, `imagespace.wesl`)**:
   - `post.wesl`: `blur_step` drops outer Gaussian taps (`5 -> 4 -> 3`), keeping the original
     5-tap denominator when full quality and renormalizing with `w_sum` for reduced taps;
     `composite` keeps `s > 0.0` when inactive (`pf == 0.0`), fades contrast-adaptive sharpening
     linearly by `1 - pf` when active, and skips its 4 neighbour loads once `s <= 0.001`.
   - `imagespace.wesl`: scales radial-blur taps from `12` down to `6` in peripheral edges.
5. **Debug Zone Visualizer (`Debug > Peripheral quality zone guide`, `imagespace.wesl`)**:
   - Overlays a subtle green tint inside the inner zone, amber across the transition band, magenta
     in the outer zone, and crisp boundary contour lines so ultrawide users can dial in
     `peripheral-inner-zone` and `peripheral-falloff` live.

## 5. Module & Settings Ownership

- Core resource, extraction plugin, pure math mirrors, settings registration, and unit tests:
  `engine/nvforever/src/peripheral_quality.rs`
- Shared Uniform types: `MediumTraceUniform` & `SsgiUniform` in `engine/nvf-shader-types/src/lib.rs`
- Settings layout & `NEEDS_CHOICE` rules: `crates/nvf-settings-layout/src/lib.rs`,
  `crates/nvf-settings-layout/default-menu.json`, `engine/nvf-play/src/settings_layout.rs`,
  `engine/nvf-platform/src/quality.rs`, `docs/settings-reference.md`
