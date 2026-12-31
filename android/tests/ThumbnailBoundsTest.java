package org.nvforever.android;

/** Pure-Java unit tests for ThumbnailBounds. */
public final class ThumbnailBoundsTest {
    private static int checks = 0;

    private static void check(boolean condition, String detail) {
        checks++;
        if (!condition) throw new AssertionError("FAILED: " + detail);
    }

    public static void main(String[] args) {
        check(ThumbnailBounds.MAX_ENCODED_CHARS == 8 * 1024 * 1024, "MAX_ENCODED_CHARS is 8 MiB");
        check(ThumbnailBounds.MAX_DIMENSION == 4096, "MAX_DIMENSION is 4096");
        check(ThumbnailBounds.MAX_SOURCE_PIXELS == 16_777_216L, "MAX_SOURCE_PIXELS is 4096*4096");
        check(ThumbnailBounds.MAX_SAMPLED_PIXELS == 1_048_576L, "MAX_SAMPLED_PIXELS is 1024*1024");

        // Invalid / overflow dimensions
        check(ThumbnailBounds.computeSampleSize(0, 100, 84, 48) <= 0, "reject zero width");
        check(ThumbnailBounds.computeSampleSize(100, 0, 84, 48) <= 0, "reject zero height");
        check(ThumbnailBounds.computeSampleSize(-1, 100, 84, 48) <= 0, "reject negative width");
        check(ThumbnailBounds.computeSampleSize(100, -1, 84, 48) <= 0, "reject negative height");
        check(ThumbnailBounds.computeSampleSize(100, 100, 0, 48) <= 0, "reject zero reqWidth");
        check(ThumbnailBounds.computeSampleSize(100, 100, 84, 0) <= 0, "reject zero reqHeight");
        check(ThumbnailBounds.computeSampleSize(4097, 100, 84, 48) <= 0, "reject width > 4096");
        check(ThumbnailBounds.computeSampleSize(100, 4097, 84, 48) <= 0, "reject height > 4096");
        check(ThumbnailBounds.computeSampleSize(Integer.MAX_VALUE, Integer.MAX_VALUE, 84, 48) <= 0, "reject int overflow");

        // Small & exact sizes stay at sample=1
        check(ThumbnailBounds.computeSampleSize(84, 48, 84, 48) == 1, "exact match sample=1");
        check(ThumbnailBounds.computeSampleSize(42, 24, 84, 48) == 1, "smaller than target sample=1");
        check(ThumbnailBounds.computeSampleSize(160, 90, 84, 48) == 1, "half below target keeps sample=1");

        // Power-of-two rounding
        check(ThumbnailBounds.computeSampleSize(168, 96, 84, 48) == 2, "2x size uses sample=2");
        check(ThumbnailBounds.computeSampleSize(336, 192, 84, 48) == 4, "4x size uses sample=4");
        check(ThumbnailBounds.computeSampleSize(672, 384, 84, 48) == 8, "8x size uses sample=8");

        // Extreme aspect ratios
        check(ThumbnailBounds.computeSampleSize(4096, 1, 84, 48) == 1, "4096x1 keeps sample=1 within pixel cap");
        check(ThumbnailBounds.computeSampleSize(1, 4096, 84, 48) == 1, "1x4096 keeps sample=1 within pixel cap");

        // 4096x4096 enforced by both target and MAX_SAMPLED_PIXELS cap
        int sampleThumb = ThumbnailBounds.computeSampleSize(4096, 4096, 84, 48);
        check(sampleThumb == 32, "4096x4096 for 84x48 gives sample=32, got " + sampleThumb);
        int sampleLargeReq = ThumbnailBounds.computeSampleSize(4096, 4096, 2048, 2048);
        check(sampleLargeReq == 4, "4096x4096 for 2048x2048 clamped to sample=4 by MAX_SAMPLED_PIXELS, got " + sampleLargeReq);
        check((long) ((4096 + sampleLargeReq - 1) / sampleLargeReq) * ((4096 + sampleLargeReq - 1) / sampleLargeReq)
            <= ThumbnailBounds.MAX_SAMPLED_PIXELS, "sampled pixels within cap");

        // Every returned sample is a power of two
        for (int w : new int[]{100, 513, 1920, 4096}) {
            for (int h : new int[]{1, 100, 1080, 4096}) {
                int s = ThumbnailBounds.computeSampleSize(w, h, 84, 48);
                check(s > 0 && (s & (s - 1)) == 0, "power of two sample for " + w + "x" + h);
            }
        }

        System.out.println("ThumbnailBoundsTest: PASS (" + checks + " checks)");
    }
}
