package org.nvforever.android;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/** Pure-Java byte and entry count budget for SAF game and mod imports. */
final class ImportBudget {
    static final long GAME_MAX_BYTES = 32L * 1024L * 1024L * 1024L;
    static final int GAME_MAX_ENTRIES = 250_000;
    static final long MOD_MAX_BYTES = 4L * 1024L * 1024L * 1024L;
    static final int MOD_MAX_ENTRIES = 100_000;
    static final long MOD_ARCHIVE_MAX_BYTES = 4L * 1024L * 1024L * 1024L;
    static final int MOD_ARCHIVE_MAX_ENTRIES = 1;

    private final long maxBytes;
    private final int maxEntries;
    private long usedBytes;
    private int usedEntries;

    ImportBudget(long maxBytes, int maxEntries) {
        if (maxBytes < 0 || maxEntries < 0) {
            throw new IllegalArgumentException("Import budget limits must be non-negative");
        }
        this.maxBytes = maxBytes;
        this.maxEntries = maxEntries;
    }

    void recordEntry() throws IOException {
        if (usedEntries >= maxEntries) {
            throw new IOException("Import exceeded allowed file count limit");
        }
        usedEntries++;
    }

    void recordBytes(long count) throws IOException {
        if (count < 0 || count > maxBytes - usedBytes) {
            throw new IOException("Import exceeded allowed size limit");
        }
        usedBytes += count;
    }

    long usedBytes() {
        return usedBytes;
    }

    int usedEntries() {
        return usedEntries;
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
