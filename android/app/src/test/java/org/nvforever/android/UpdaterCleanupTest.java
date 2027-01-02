package org.nvforever.android;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Comparator;

/** Pure-Java unit tests for UpdaterCleanup. */
public final class UpdaterCleanupTest {
    private static int checks = 0;

    private static void check(boolean condition, String detail) {
        checks++;
        if (!condition) throw new AssertionError("FAILED: " + detail);
    }

    public static void main(String[] args) throws Exception {
        Path temp = Files.createTempDirectory("nvf-updater-cleanup-");
        try {
            File staging = new File(temp.toFile(), "updates-staging");
            File updates = new File(temp.toFile(), "updates");

            // Missing and null directories are safe no-ops.
            check(UpdaterCleanup.cleanAbandoned(null, null) == 0, "null dirs return 0");
            check(UpdaterCleanup.cleanAbandoned(staging, updates) == 0, "missing dirs return 0");

            check(staging.mkdirs() && updates.mkdirs(), "create test dirs");
            File staleApk = new File(staging, "update-123.apk");
            File staleTmp = new File(staging, "old.tmp");
            File nestedDir = new File(staging, "nested");
            check(nestedDir.mkdirs(), "create nested staging dir");
            File nestedFile = new File(nestedDir, "partial.bin");
            File legacyPart = new File(updates, "NVForever-v0.8.1-android-arm64.apk.part");
            File verifiedApk = new File(updates, "NVForever-v0.8.1-android-arm64.apk");
            File partNamedDir = new File(updates, "keep-dir.part");
            check(partNamedDir.mkdirs(), "create dir ending in .part");

            Files.writeString(staleApk.toPath(), "stale", StandardCharsets.UTF_8);
            Files.writeString(staleTmp.toPath(), "tmp", StandardCharsets.UTF_8);
            Files.writeString(nestedFile.toPath(), "nested", StandardCharsets.UTF_8);
            Files.writeString(legacyPart.toPath(), "part", StandardCharsets.UTF_8);
            Files.writeString(verifiedApk.toPath(), "verified", StandardCharsets.UTF_8);

            int removed = UpdaterCleanup.cleanAbandoned(staging, updates);
            check(removed == 5, "removed all 4 staging entries and 1 legacy .part file, got " + removed);
            check(staging.isDirectory(), "staging dir itself kept");
            check(!staleApk.exists(), "stale staged apk deleted");
            check(!staleTmp.exists(), "stale staged tmp deleted");
            check(!nestedDir.exists(), "nested staging dir deleted");
            check(!legacyPart.exists(), "legacy .part file in updates deleted");
            check(verifiedApk.isFile(), "verified apk in updates preserved");
            check(partNamedDir.isDirectory(), "directory ending in .part not deleted");

            // Idempotent second call.
            check(UpdaterCleanup.cleanAbandoned(staging, updates) == 0, "second cleanup is a no-op");

            System.out.println("UpdaterCleanupTest: PASS (" + checks + " checks)");
        } finally {
            try (var paths = Files.walk(temp)) {
                for (Path p : paths.sorted(Comparator.reverseOrder()).toList()) Files.deleteIfExists(p);
            }
        }
    }
}
