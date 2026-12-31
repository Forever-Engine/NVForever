package org.nvforever.android;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicLong;

/** Pure-Java unit tests for ImportBudget. */
public final class ImportBudgetTest {
    private static int checks = 0;

    private static void check(boolean condition, String detail) {
        checks++;
        if (!condition) throw new AssertionError("FAILED: " + detail);
    }

    private static IOException expectIOException(RunnableWithIO action, String detail) {
        try {
            action.run();
        } catch (IOException e) {
            check(true, detail);
            return e;
        }
        check(false, detail);
        return null;
    }

    @FunctionalInterface
    private interface RunnableWithIO {
        void run() throws IOException;
    }

    public static void main(String[] args) throws Exception {
        long gib = 1024L * 1024L * 1024L;
        long mib = 1024L * 1024L;

        check(ImportBudget.MIN_FREE_SPACE_RESERVE_BYTES == 256L * mib, "safety reserve is 256 MiB");
        check(ImportBudget.GAME_MAX_ENTRIES == 250_000, "game entry cap");
        check(ImportBudget.MOD_MAX_ENTRIES == 100_000, "mod entry cap");
        check(ImportBudget.MOD_ARCHIVE_MAX_ENTRIES == 1, "archive entry cap");

        // Large (>4 GiB mod and >32 GiB game) imports are allowed when usable space keeps reserve.
        ImportBudget largeMod = new ImportBudget(ImportBudget.MOD_MAX_ENTRIES, ImportBudget.MIN_FREE_SPACE_RESERVE_BYTES, () -> 10L * gib);
        largeMod.checkArchiveSize(5L * gib);
        largeMod.recordBytes(5L * gib);
        check(largeMod.usedBytes() == 5L * gib, ">4 GiB mod allowed when free space suffices");

        ImportBudget largeGame = new ImportBudget(ImportBudget.GAME_MAX_ENTRIES, ImportBudget.MIN_FREE_SPACE_RESERVE_BYTES, () -> 50L * gib);
        largeGame.recordBytes(40L * gib);
        check(largeGame.usedBytes() == 40L * gib, ">32 GiB game folder allowed when free space suffices");

        // Exact reserve boundary passes, 1 byte less refuses with clear message.
        long exactFree = 5L * gib + ImportBudget.MIN_FREE_SPACE_RESERVE_BYTES;
        ImportBudget exactBudget = new ImportBudget(1, ImportBudget.MIN_FREE_SPACE_RESERVE_BYTES, () -> exactFree);
        exactBudget.checkArchiveSize(5L * gib);
        check(true, "exact reserve boundary allowed");

        ImportBudget shortByOne = new ImportBudget(1, ImportBudget.MIN_FREE_SPACE_RESERVE_BYTES, () -> exactFree - 1);
        IOException exactFail = expectIOException(() -> shortByOne.checkArchiveSize(5L * gib),
            "1 byte below reserve refused upfront");
        check(exactFail.getMessage().contains("5.25 GiB") && exactFail.getMessage().contains("256.0 MiB"),
            "upfront refusal reports required total and reserve");

        // Upfront archive size refusal with clear shortfall message.
        ImportBudget archiveRefuse = new ImportBudget(1, ImportBudget.MIN_FREE_SPACE_RESERVE_BYTES, () -> 3L * gib);
        IOException archiveErr = expectIOException(() -> archiveRefuse.checkArchiveSize(5L * gib),
            "oversized archive refused upfront");
        check(archiveErr.getMessage().contains("Not enough free storage space")
                && archiveErr.getMessage().contains("5.25 GiB")
                && archiveErr.getMessage().contains("3.00 GiB")
                && archiveErr.getMessage().contains("2.25 GiB"),
            "archive refusal explains needed, available, and shortfall: " + archiveErr.getMessage());

        // Unknown archive size (-1) is deferred to mid-copy checks.
        archiveRefuse.checkArchiveSize(-1L);
        check(true, "unknown archive size skips upfront refusal");

        // Overflow safety and negative count rejection.
        ImportBudget nearMax = new ImportBudget(10, 100, () -> 1000);
        nearMax.recordBytes(10);
        expectIOException(() -> nearMax.recordBytes(Long.MAX_VALUE), "Long.MAX_VALUE rejected without overflow");
        expectIOException(() -> nearMax.recordBytes(-1), "negative byte count rejected");
        check(nearMax.usedBytes() == 10, "overflow/negative did not mutate usedBytes");

        // Cumulative entry count limit (files + directories).
        ImportBudget entries = new ImportBudget(3, 10, () -> 1000);
        entries.recordEntry();
        entries.recordEntry();
        entries.recordEntry();
        check(entries.usedEntries() == 3, "exact entry limit accepted");
        IOException entryErr = expectIOException(entries::recordEntry, "+1 entry over limit rejected");
        check(entryErr.getMessage().contains("3"), "entry error names limit");
        check(entries.usedEntries() == 3, "rejected entry not counted");

        // copyBounded succeeds while free space stays above reserve.
        byte[] payload = new byte[10];
        Arrays.fill(payload, (byte) 42);
        AtomicLong freeOk = new AtomicLong(20);
        ImportBudget copyOk = new ImportBudget(1, 10, freeOk::get);
        copyOk.recordEntry();
        ByteArrayOutputStream outOk = new ByteArrayOutputStream();
        ImportBudget.copyBounded(new ByteArrayInputStream(payload), outOk, new byte[4], copyOk);
        check(Arrays.equals(payload, outOk.toByteArray()), "copyBounded exact fit copies all bytes");
        check(copyOk.usedBytes() == 10, "copyBounded tracks bytes");

        // copyBounded stops mid-copy when usable space drops into reserve.
        byte[] chunked = new byte[12];
        Arrays.fill(chunked, (byte) 7);
        AtomicLong freeLow = new AtomicLong(100);
        ImportBudget copyFail = new ImportBudget(1, 10, () -> {
            // Allow first 4-byte chunk, then simulate disk dropping to 12 bytes free (only 2 above reserve).
            return freeLow.get() == 100 ? freeLow.getAndSet(12) : freeLow.get();
        });
        ByteArrayOutputStream outFail = new ByteArrayOutputStream();
        IOException midErr = expectIOException(
            () -> ImportBudget.copyBounded(new ByteArrayInputStream(chunked), outFail, new byte[4], copyFail),
            "copyBounded stops mid-copy when free space drops below reserve");
        check(outFail.size() == 4, "copyBounded stopped before writing chunk that breaches reserve, wrote " + outFail.size());
        check(midErr.getMessage().contains("Not enough free storage space"),
            "mid-copy refusal reports low storage space: " + midErr.getMessage());

        // Negative free space supplier treated safely as 0.
        ImportBudget negativeFree = new ImportBudget(1, 256, () -> -50);
        IOException negErr = expectIOException(() -> negativeFree.recordBytes(1), "negative usable space refused");
        check(negErr.getMessage().contains("0 B available"), "negative usable space formatted as 0 B");

        System.out.println("ImportBudgetTest: PASS (" + checks + " checks)");
    }
}
