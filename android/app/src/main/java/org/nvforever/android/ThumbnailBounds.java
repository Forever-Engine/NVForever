package org.nvforever.android;

/** Pure-Java bounds and power-of-two downsampling helper for save-preview thumbnails. */
final class ThumbnailBounds {
    /** [design] Upper bound in Base64 characters for encoded save-preview thumbnails (8 MiB). */
    static final int MAX_ENCODED_CHARS = 8 * 1024 * 1024;
    /** [design] Maximum decoded width or height in pixels for save-preview thumbnails. */
    static final int MAX_DIMENSION = 4096;
    /** [design] Maximum decoded source pixel count before downsampling (4096 x 4096). */
    static final long MAX_SOURCE_PIXELS = 16_777_216L;
    /** [design] Maximum sampled pixel count kept in memory (1024 x 1024). */
    static final long MAX_SAMPLED_PIXELS = 1_048_576L;

    private ThumbnailBounds() {}

    static int computeSampleSize(int width, int height, int reqWidth, int reqHeight) {
        if (width <= 0 || height <= 0 || reqWidth <= 0 || reqHeight <= 0) return 0;
        if (width > MAX_DIMENSION || height > MAX_DIMENSION) return 0;
        if ((long) width * (long) height > MAX_SOURCE_PIXELS) return 0;
        int sample = 1;
        if (height > reqHeight || width > reqWidth) {
            int halfHeight = height / 2;
            int halfWidth = width / 2;
            while ((halfHeight / sample) >= reqHeight && (halfWidth / sample) >= reqWidth) {
                if (sample >= (1 << 29)) return 0;
                sample *= 2;
            }
        }
        while ((long) ceilDiv(width, sample) * (long) ceilDiv(height, sample) > MAX_SAMPLED_PIXELS) {
            if (sample >= (1 << 29)) return 0;
            sample *= 2;
        }
        return sample;
    }

    private static int ceilDiv(int value, int divisor) {
        return (value + divisor - 1) / divisor;
    }
}
