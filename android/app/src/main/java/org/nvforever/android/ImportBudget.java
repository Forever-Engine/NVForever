package org.nvforever.android;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.Locale;

/**
 * Pure-Java free-space reserve and entry count budget for SAF game and mod imports.
 * Stops imports when usable storage would drop below {@link #MIN_FREE_SPACE_RESERVE_BYTES}
 * instead of imposing fixed 4 GiB / 32 GiB byte caps.
 */
final class ImportBudget {
    /** [design] Safety reserve of free storage kept untouched during SAF imports (256 MiB). */
    static final long MIN_FREE_SPACE_RESERVE_BYTES = 256L * 1024L * 1024L;
    /** [design] Entry count guard (files + directories) for game folder imports. */
    static final int GAME_MAX_ENTRIES = 250_000;
    /** [design] Entry count guard (files + directories) for mod folder imports. */
    static final int MOD_MAX_ENTRIES = 100_000;
    /** [design] Single-file entry limit for mod archive imports. */
    static final int MOD_ARCHIVE_MAX_ENTRIES = 1;

    @FunctionalInterface
    interface FreeSpaceSupplier {
        long usableSpaceBytes();
    }

    private final int maxEntries;
    private final long reserveBytes;
    private final FreeSpaceSupplier freeSpace;
    private long usedBytes;
    private int usedEntries;

    ImportBudget(int maxEntries, File targetDir) {
        this(maxEntries, MIN_FREE_SPACE_RESERVE_BYTES, requireDir(targetDir)::getUsableSpace);
    }

    ImportBudget(int maxEntries, long reserveBytes, FreeSpaceSupplier freeSpace) {
        if (maxEntries < 0 || reserveBytes < 0 || freeSpace == null) {
            throw new IllegalArgumentException("Import budget arguments must be valid and non-negative");
        }
        this.maxEntries = maxEntries;
        this.reserveBytes = reserveBytes;
        this.freeSpace = freeSpace;
    }

    private static File requireDir(File dir) {
        if (dir == null) {
            throw new IllegalArgumentException("Import target directory must not be null");
        }
        return dir;
    }

    void recordEntry() throws IOException {
        if (usedEntries >= maxEntries) {
            throw new IOException("Import exceeded allowed file count limit (" + maxEntries + ")");
        }
        usedEntries++;
    }

    /**
     * Checks an upfront archive size from {@code OpenableColumns.SIZE} before copying.
     * Negative sizes mean the provider did not report a size, so mid-copy checks apply.
     */
    void checkArchiveSize(long reportedSize) throws IOException {
        if (reportedSize < 0) return;
        checkSpaceFor(reportedSize);
    }

    void checkSpaceFor(long additionalBytes) throws IOException {
        if (additionalBytes < 0) {
            throw new IOException("Invalid import size");
        }
        long usable = Math.max(0L, freeSpace.usableSpaceBytes());
        if (additionalBytes > Long.MAX_VALUE - reserveBytes) {
            throw new IOException("Not enough free storage space to import: more than "
                + formatBytes(reserveBytes) + " reserve required (" + formatBytes(usable) + " available).");
        }
        long needed = additionalBytes + reserveBytes;
        if (usable < needed) {
            long shortfall = needed - usable;
            throw new IOException("Not enough free storage space to import: need at least "
                + formatBytes(needed) + " free (" + formatBytes(additionalBytes) + " plus "
                + formatBytes(reserveBytes) + " reserve), " + formatBytes(usable)
                + " available (" + formatBytes(shortfall) + " more needed).");
        }
    }

    void recordBytes(long count) throws IOException {
        if (count < 0) {
            throw new IOException("Invalid import size");
        }
        if (count > 0) {
            checkSpaceFor(count);
        }
        if (count > Long.MAX_VALUE - usedBytes) {
            throw new IOException("Import size counter overflow");
        }
        usedBytes += count;
    }

    long usedBytes() {
        return usedBytes;
    }

    int usedEntries() {
        return usedEntries;
    }

    static String formatBytes(long bytes) {
        if (bytes < 0) bytes = 0;
        if (bytes >= 1024L * 1024L * 1024L) {
            return String.format(Locale.ROOT, "%.2f GiB", bytes / (1024.0 * 1024.0 * 1024.0));
        }
        if (bytes >= 1024L * 1024L) {
            return String.format(Locale.ROOT, "%.1f MiB", bytes / (1024.0 * 1024.0));
        }
        if (bytes >= 1024L) {
            return String.format(Locale.ROOT, "%.1f KiB", bytes / 1024.0);
        }
        return bytes + " B";
    }

    static void copyBounded(InputStream in, OutputStream out, byte[] buffer, ImportBudget budget) throws IOException {
        if (in == null || out == null || buffer == null || buffer.length == 0 || budget == null) {
            throw new IllegalArgumentException("Invalid bounded copy arguments");
        }
        int n;
        while ((n = in.read(buffer)) != -1) {
            budget.recordBytes(n);
            out.write(buffer, 0, n);
        }
    }
}
