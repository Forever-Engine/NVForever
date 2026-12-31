package org.nvforever.android;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.concurrent.Callable;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.atomic.AtomicInteger;

/** Pure-Java unit tests for EngineErrorHandoff. */
public final class EngineErrorHandoffTest {
    private static int checks = 0;

    private static void check(boolean condition, String detail) {
        checks++;
        if (!condition) throw new AssertionError("FAILED: " + detail);
    }

    public static void main(String[] args) throws Exception {
        Path temp = Files.createTempDirectory("nvf-error-handoff-");
        try {
            File dir = temp.toFile();
            check(EngineErrorHandoff.consume(null) == null, "null dir returns null");
            check(EngineErrorHandoff.consume(new File(dir, "missing")) == null, "missing dir returns null");
            check(EngineErrorHandoff.consume(dir) == null, "missing file returns null");

            check(!EngineErrorHandoff.write(null, "no dir"), "null dir write returns false");
            check(!EngineErrorHandoff.write(dir, null), "null message write returns false");
            check(!EngineErrorHandoff.write(dir, ""), "empty message write returns false");
            check(EngineErrorHandoff.consume(dir) == null, "empty/null write is ignored");

            // Failed write when target directory path is actually a regular file
            File blocker = new File(dir, "not-a-dir");
            Files.writeString(blocker.toPath(), "x", StandardCharsets.UTF_8);
            check(!EngineErrorHandoff.write(blocker, "cannot create dir"), "write into non-directory returns false");

            // Fallback resolution with EXTRA_ERROR_WRITE_FAILED flag
            check("error_write_failed".equals(EngineErrorHandoff.EXTRA_ERROR_WRITE_FAILED), "intent extra key matches");
            check(EngineErrorHandoff.resolveMessage(null, false) == null, "no handoff and no flag returns null");
            check(EngineErrorHandoff.WRITE_FAILED_MESSAGE.equals(EngineErrorHandoff.resolveMessage(null, true)), "write-failed flag shows fixed sentence when file absent");
            check(EngineErrorHandoff.WRITE_FAILED_MESSAGE.equals(EngineErrorHandoff.resolveMessage("", true)), "write-failed flag shows fixed sentence when message empty");
            check("saved reason".equals(EngineErrorHandoff.resolveMessage("saved reason", true)), "handoff file wins over write-failed flag");
            check("saved reason".equals(EngineErrorHandoff.resolveMessage("saved reason", false)), "handoff file returned when write-failed flag false");

            // One-shot delivery
            check(EngineErrorHandoff.write(dir, "Engine stopped cleanly"), "valid write returns true");
            check("Engine stopped cleanly".equals(EngineErrorHandoff.consume(dir)), "consume returns written message");
            check(EngineErrorHandoff.consume(dir) == null, "second consume returns null");

            // Replacement keeps latest
            check(EngineErrorHandoff.write(dir, "first"), "first write returns true");
            check(EngineErrorHandoff.write(dir, "second"), "second write returns true");
            check("second".equals(EngineErrorHandoff.consume(dir)), "latest write wins");
            check(EngineErrorHandoff.consume(dir) == null, "no leftover message");

            // Bounded UTF-8 truncation (multi-byte and 4-byte surrogate pairs)
            String asciiLong = "A".repeat(EngineErrorHandoff.MAX_BYTES + 200);
            check(EngineErrorHandoff.write(dir, asciiLong), "long ASCII write returns true");
            String asciiOut = EngineErrorHandoff.consume(dir);
            check(asciiOut != null && asciiOut.length() == EngineErrorHandoff.MAX_BYTES, "ASCII truncated to MAX_BYTES");

            String prefix = "x".repeat(EngineErrorHandoff.MAX_BYTES - 1);
            String withEmoji = prefix + "\uD83D\uDE80tail"; // 4-byte codepoint straddling boundary
            check(EngineErrorHandoff.write(dir, withEmoji), "emoji write returns true");
            String emojiOut = EngineErrorHandoff.consume(dir);
            check(prefix.equals(emojiOut), "4-byte surrogate pair is not split");
            check(emojiOut.getBytes(StandardCharsets.UTF_8).length <= EngineErrorHandoff.MAX_BYTES, "UTF-8 byte limit respected");

            String prefix3 = "x".repeat(EngineErrorHandoff.MAX_BYTES - 2);
            String withCjk = prefix3 + "\u4E2D"; // 3-byte char straddling boundary
            check(EngineErrorHandoff.write(dir, withCjk), "cjk write returns true");
            String cjkOut = EngineErrorHandoff.consume(dir);
            check(prefix3.equals(cjkOut), "3-byte UTF-8 char is not split");

            String exactCjk = "x".repeat(EngineErrorHandoff.MAX_BYTES - 3) + "\u4E2D";
            check(EngineErrorHandoff.write(dir, exactCjk), "exact cjk write returns true");
            String exactCjkOut = EngineErrorHandoff.consume(dir);
            check(exactCjk.equals(exactCjkOut), "exact-fit 3-byte UTF-8 char preserved");

            // Concurrent claims deliver exactly once
            check(EngineErrorHandoff.write(dir, "once-only"), "concurrent seed write returns true");
            int threads = 8;
            ExecutorService pool = Executors.newFixedThreadPool(threads);
            try {
                CountDownLatch ready = new CountDownLatch(threads);
                CountDownLatch start = new CountDownLatch(1);
                AtomicInteger winners = new AtomicInteger();
                List<Callable<String>> tasks = new ArrayList<>();
                for (int t = 0; t < threads; t++) {
                    tasks.add(() -> {
                        ready.countDown();
                        start.await();
                        String msg = EngineErrorHandoff.consume(dir);
                        if (msg != null) winners.incrementAndGet();
                        return msg;
                    });
                }
                List<Future<String>> futures = new ArrayList<>();
                for (Callable<String> task : tasks) futures.add(pool.submit(task));
                ready.await();
                start.countDown();
                for (Future<String> f : futures) {
                    String val = f.get();
                    if (val != null) check("once-only".equals(val), "concurrent value matches");
                }
                check(winners.get() == 1, "exactly one concurrent consumer succeeded, got " + winners.get());
            } finally {
                pool.shutdownNow();
            }

            check(EngineErrorHandoff.consume(dir) == null, "nothing remains after concurrent claim");
            System.out.println("EngineErrorHandoffTest: PASS (" + checks + " checks)");
        } finally {
            try (var paths = Files.walk(temp)) {
                for (Path p : paths.sorted(Comparator.reverseOrder()).toList()) Files.deleteIfExists(p);
            }
        }
    }
}
