# HDR10 with DLSS Frame Generation (#5513)

[documented] NVIDIA Streamline 2.14.16, ProgrammingGuideDLSS_G.md sections 5.1 and 11,
requires matching colour spaces for the HUD-less image and back buffer. Frame generation
does not support FP16 scRGB. Use 10-bit RGB with BT.2100 PQ for HDR.
https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/docs/ProgrammingGuideDLSS_G.md

[design] Adapt ssdevsource's GPL contribution eb40c49e61524c9d3850db454b6261d61841ab19
to the existing HDR and frame generation controls. Only request PQ for HDR with DLSS-G.
Require the display to advertise the exact format and colour-space pair. Otherwise keep
the original SDR or scRGB surface. Hold DLSS-G on scRGB and tell the player why.
Re-evaluate on a display or mode change. Keep SDR, FSR and the calibration controls unchanged.

[design] Use the original patch's Rec.709 to Rec.2020 matrix, ST 2084 transfer function
(10,000 nits at code 1), and half-code dither for the window. Encode the tagged image
without dither to avoid introducing temporal noise. The same paper white and gamma
setting apply to the window and the tagged copy. Vulkan format 64 is
VK_FORMAT_A2B10G10R10_UNORM_PACK32 (Vulkan headers, VkFormat).

[observed] On 2026-12-31 a local prototype on Windows with an RTX 5070 Ti, in Goodsprings
at 3440x1440 with DLSS Quality and 2x, logged 2.00 presented per real frame for two
consecutive 10-second samples in HDR10. The previous scRGB run logged 1.00.
See the dlssg-hdr10 smoke scenario for the reproduction. No original game behaviour
or data format changes are involved.

[documented] Streamline ProgrammingGuideDLSS_G.md §11.0 (linked above) advises against
two-bit alpha for UI colour and alpha. [design] Keep the HDR10 window and HUD-less
copy in format 64. Store the premultiplied PQ UI and its coverage in Rgba16Float
(Vulkan VkFormat 97, VK_FORMAT_R16G16B16A16_SFLOAT), preserving all 256 alpha levels.
Only show the HDR warning when DLSS-G has loaded. The restart note takes precedence.

[design] For screenshots, photos and report pictures, invert the window shader's
ST 2084 and Rec.709-to-Rec.2020 operations before the existing scRGB conversion.
The 1024-entry table maps each ten-bit code to linear intensity in 80-nit units.
The test vectors use the forward shader equations at 200 nits, rounded to the nearest
code. The capture's own format identifies PQ even if the display switches meanwhile.
