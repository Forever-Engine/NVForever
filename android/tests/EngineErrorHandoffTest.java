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

            EngineErrorHandoff.write(dir, null);
            EngineErrorHandoff.write(dir, "");
            check(EngineErrorHandoff.consume(dir) == null, "empty/null write is ignored");

            // One-shot delivery
            EngineErrorHandoff.write(dir, "Engine stopped cleanly");
            check("Engine stopped cleanly".equals(EngineErrorHandoff.consume(dir)), "consume returns written message");
            check(EngineErrorHandoff.consume(dir) == null, "second consume returns null");

            // Replacement keeps latest
            EngineErrorHandoff.write(dir, "first");
            EngineErrorHandoff.write(dir, "second");
            check("second".equals(EngineErrorHandoff.consume(dir)), "latest write wins");
            check(EngineErrorHandoff.consume(dir) == null, "no leftover message");

            // Bounded UTF-8 truncation (multi-byte and 4-byte surrogate pairs)
            String asciiLong = "A".repeat(EngineErrorHandoff.MAX_BYTES + 200);
            EngineErrorHandoff.write(dir, asciiLong);
            String asciiOut = EngineErrorHandoff.consume(dir);
            check(asciiOut != null && asciiOut.length() == EngineErrorHandoff.MAX_BYTES, "ASCII truncated to MAX_BYTES");

            String prefix = "x".repeat(EngineErrorHandoff.MAX_BYTES - 1);
            String withEmoji = prefix + "\uD83D\uDE80tail"; // 4-byte codepoint straddling boundary
            EngineErrorHandoff.write(dir, withEmoji);
            String emojiOut = EngineErrorHandoff.consume(dir);
            check(prefix.equals(emojiOut), "4-byte surrogate pair is not split");
            check(emojiOut.getBytes(StandardCharsets.UTF_8).length <= EngineErrorHandoff.MAX_BYTES, "UTF-8 byte limit respected");

            String prefix3 = "x".repeat(EngineErrorHandoff.MAX_BYTES - 2);
            String withCjk = prefix3 + "\u4E2D"; // 3-byte char straddling boundary
            EngineErrorHandoff.write(dir, withCjk);
            String cjkOut = EngineErrorHandoff.consume(dir);
            check(prefix3.equals(cjkOut), "3-byte UTF-8 char is not split");

            String exactCjk = "x".repeat(EngineErrorHandoff.MAX_BYTES - 3) + "\u4E2D";
            EngineErrorHandoff.write(dir, exactCjk);
            String exactCjkOut = EngineErrorHandoff.consume(dir);
            check(exactCjk.equals(exactCjkOut), "exact-fit 3-byte UTF-8 char preserved");

            // Concurrent claims deliver exactly once
            EngineErrorHandoff.write(dir, "once-only");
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
