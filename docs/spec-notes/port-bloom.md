# HDR bloom bright-pass clamping and blur spacing

[design] Scale each `bright` pass sample in `engine/nvforever/src/post.wesl` by `min(1.0, 1.0 / max(max(s.r, max(s.g, s.b)), 1e-4))` (no-op for SDR samples `<= 1.0`; holds HDR output values above `1.0` to white), and tighten `blur` tap spacing from `2.0` to `1.5` quarter-size texels so the bilinear taps leave no grid gaps. Requires graphics board review before merge.

[observed: Forever-Sunset, 2026-12-02] With HDR output enabled (`hdr.rs`, `GAME_HDR` leaves fp16 values above `1.0` past tonemapping into `post_pass`), Megaton's string lights bloomed far too strongly and showed the blur taps as a grid.

Ported from [Forever-Sunset a0100c603](https://github.com/FadedLight/Forever-Sunset/commit/a0100c60377a660ba4add812b8da68283a0690bc) (unchanged in `0485daf0ab`). DCO certified by FadedLight in #9368.
