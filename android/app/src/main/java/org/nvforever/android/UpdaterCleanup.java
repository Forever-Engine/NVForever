package org.nvforever.android;

import java.io.File;
import java.nio.file.Files;

/** Pure-Java cleanup helper for abandoned APK update staging and legacy partial files. */
final class UpdaterCleanup {
    private UpdaterCleanup() {}

    /**
     * Best-effort cleanup run before starting a new APK download:
     * removes old files inside {@code stagingDir} ({@code cache/updates-staging})
     * and leftover {@code *.part} files inside {@code updatesDir} ({@code cache/updates})
     * from earlier app versions, without removing verified APKs.
     */
    static int cleanAbandoned(File stagingDir, File updatesDir) {
        int removed = 0;
        if (stagingDir != null && stagingDir.isDirectory()) {
            File[] children = stagingDir.listFiles();
            if (children != null) {
                for (File child : children) {
                    removed += deleteTreeBestEffort(child);
                }
            }
        }
        if (updatesDir != null && updatesDir.isDirectory()) {
            File[] children = updatesDir.listFiles();
            if (children != null) {
                for (File child : children) {
                    String name = child.getName();
                    if (name.endsWith(".part") && (Files.isSymbolicLink(child.toPath()) || child.isFile())) {
                        if (child.delete()) removed++;
                    }
                }
            }
        }
        return removed;
    }

    private static int deleteTreeBestEffort(File file) {
        int removed = 0;
        if (!Files.isSymbolicLink(file.toPath()) && file.isDirectory()) {
            File[] children = file.listFiles();
            if (children != null) {
                for (File child : children) {
                    removed += deleteTreeBestEffort(child);
                }
            }
        }
        if (file.delete()) removed++;
        return removed;
    }
}
