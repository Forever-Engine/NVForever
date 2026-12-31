package org.nvforever.android;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.util.Arrays;

/** Pure-Java unit tests for ImportBudget. */
public final class ImportBudgetTest {
    private static int checks = 0;

    private static void check(boolean condition, String detail) {
        checks++;
        if (!condition) throw new AssertionError("FAILED: " + detail);
    }

    private static void expectIOException(RunnableWithIO action, String detail) {
        boolean failed = false;
        try {
            action.run();
        } catch (IOException e) {
            failed = true;
        }
        check(failed, detail);
    }

    @FunctionalInterface
    private interface RunnableWithIO {
        void run() throws IOException;
    }

    public static void main(String[] args) throws Exception {
        check(ImportBudget.GAME_MAX_BYTES == 32L * 1024L * 1024L * 1024L, "game byte cap 32 GiB");
        check(ImportBudget.GAME_MAX_ENTRIES == 250_000, "game entry cap");
        check(ImportBudget.MOD_MAX_BYTES == 4L * 1024L * 1024L * 1024L, "mod byte cap 4 GiB");
        check(ImportBudget.MOD_MAX_ENTRIES == 100_000, "mod entry cap");
        check(ImportBudget.MOD_ARCHIVE_MAX_BYTES == 4L * 1024L * 1024L * 1024L, "archive byte cap 4 GiB");
        check(ImportBudget.MOD_ARCHIVE_MAX_ENTRIES == 1, "archive entry cap");

        // Exact byte limit and +1 over
        ImportBudget b = new ImportBudget(10, 3);
        b.recordBytes(4);
        b.recordBytes(6);
        check(b.usedBytes() == 10, "exact byte limit accepted");
        expectIOException(() -> b.recordBytes(1), "+1 byte over limit rejected");
        check(b.usedBytes() == 10, "rejected bytes not counted");

        // Overflow safety and negative count rejection
        ImportBudget nearMax = new ImportBudget(100, 10);
        nearMax.recordBytes(10);
        expectIOException(() -> nearMax.recordBytes(Long.MAX_VALUE), "Long.MAX_VALUE rejected without overflow");
        expectIOException(() -> nearMax.recordBytes(-1), "negative byte count rejected");
        check(nearMax.usedBytes() == 10, "overflow/negative did not mutate usedBytes");

        // Cumulative entry count limit (files + directories)
        b.recordEntry();
        b.recordEntry();
        b.recordEntry();
        check(b.usedEntries() == 3, "exact entry limit accepted");
        expectIOException(b::recordEntry, "+1 entry over limit rejected");
        check(b.usedEntries() == 3, "rejected entry not counted");

        // copyBounded exact fit
        byte[] payload = new byte[10];
        Arrays.fill(payload, (byte) 42);
        ImportBudget copyOk = new ImportBudget(10, 1);
        copyOk.recordEntry();
        ByteArrayOutputStream outOk = new ByteArrayOutputStream();
        ImportBudget.copyBounded(new ByteArrayInputStream(payload), outOk, new byte[4], copyOk);
        check(Arrays.equals(payload, outOk.toByteArray()), "copyBounded exact fit copies all bytes");
        check(copyOk.usedBytes() == 10, "copyBounded tracks bytes");

        // copyBounded rejects +1 byte
        byte[] tooBig = new byte[11];
        Arrays.fill(tooBig, (byte) 7);
        ImportBudget copyFail = new ImportBudget(10, 1);
        ByteArrayOutputStream outFail = new ByteArrayOutputStream();
        expectIOException(() -> ImportBudget.copyBounded(new ByteArrayInputStream(tooBig), outFail, new byte[4], copyFail),
            "copyBounded rejects oversized stream");
        check(outFail.size() <= 10, "copyBounded stops before writing past limit");

        System.out.println("ImportBudgetTest: PASS (" + checks + " checks)");
    }
}
