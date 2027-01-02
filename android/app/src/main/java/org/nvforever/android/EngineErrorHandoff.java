package org.nvforever.android;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.AtomicMoveNotSupportedException;
import java.nio.file.Files;
import java.nio.file.NoSuchFileException;
import java.nio.file.StandardCopyOption;
import java.util.UUID;

/**
 * Private one-shot file handoff for fatal engine stop messages between {@code :game}
 * and {@code LauncherActivity}, avoiding untrusted intent extras.
 */
final class EngineErrorHandoff {
    /** [design] Upper bound in UTF-8 bytes for one-shot engine stop handoff messages. */
    static final int MAX_BYTES = 4096;
    static final String EXTRA_ERROR_WRITE_FAILED = "error_write_failed";
    static final String WRITE_FAILED_MESSAGE = "The game stopped, and the reason could not be saved.";
    private static final String PENDING_NAME = "engine-error.pending";

    private EngineErrorHandoff() {}

    static String resolveMessage(String handoffMessage, boolean writeFailed) {
        if (handoffMessage != null && !handoffMessage.isEmpty()) return handoffMessage;
        return writeFailed ? WRITE_FAILED_MESSAGE : null;
    }

    static String truncateUtf8(String message, int maxBytes) {
        if (message == null || message.isEmpty() || maxBytes <= 0) return "";
        int usedBytes = 0;
        int i = 0;
        int len = message.length();
        while (i < len) {
            int cp = message.codePointAt(i);
            int charCount = Character.charCount(cp);
            int cpBytes;
            if (cp <= 0x7F) cpBytes = 1;
            else if (cp <= 0x7FF) cpBytes = 2;
            else if (cp <= 0xFFFF) cpBytes = 3;
            else cpBytes = 4;
            if (usedBytes + cpBytes > maxBytes) break;
            usedBytes += cpBytes;
            i += charCount;
        }
        return i == len ? message : message.substring(0, i);
    }

    static boolean write(File dir, String message) {
        if (dir == null || message == null || message.isEmpty()) return false;
        File tmp = null;
        try {
            if (!dir.isDirectory() && !dir.mkdirs()) return false;
            String bounded = truncateUtf8(message, MAX_BYTES);
            if (bounded.isEmpty()) return false;
            byte[] bytes = bounded.getBytes(StandardCharsets.UTF_8);
            tmp = new File(dir, "engine-error-" + UUID.randomUUID() + ".tmp");
            try (FileOutputStream out = new FileOutputStream(tmp)) {
                out.write(bytes);
            }
            File pending = new File(dir, PENDING_NAME);
            try {
                Files.move(tmp.toPath(), pending.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE);
                return true;
            } catch (AtomicMoveNotSupportedException e) {
                try {
                    Files.move(tmp.toPath(), pending.toPath(), StandardCopyOption.REPLACE_EXISTING);
                    return true;
                } catch (IOException fallback) {
                    if (tmp.renameTo(pending)) {
                        return true;
                    }
                    tmp.delete();
                    return false;
                }
            }
        } catch (IOException | SecurityException ignored) {
            // Never throw out of process shutdown while recording a stop message.
            return false;
        } finally {
            if (tmp != null && tmp.exists()) {
                tmp.delete();
            }
        }
    }

    static String consume(File dir) {
        if (dir == null || !dir.isDirectory()) return null;
        File pending = new File(dir, PENDING_NAME);
        File claim = new File(dir, "engine-error-claim-" + UUID.randomUUID() + ".tmp");
        boolean claimed;
        try {
            Files.move(pending.toPath(), claim.toPath(), StandardCopyOption.ATOMIC_MOVE);
            claimed = true;
        } catch (NoSuchFileException e) {
            return null;
        } catch (AtomicMoveNotSupportedException e) {
            claimed = pending.renameTo(claim);
        } catch (IOException | SecurityException e) {
            claimed = false;
        }
        if (!claimed) return null;
        try (FileInputStream in = new FileInputStream(claim); ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[Math.min(1024, MAX_BYTES)];
            int remaining = MAX_BYTES;
            while (remaining > 0) {
                int n = in.read(buffer, 0, Math.min(buffer.length, remaining));
                if (n < 0) break;
                out.write(buffer, 0, n);
                remaining -= n;
            }
            if (out.size() == 0) return null;
            return new String(out.toByteArray(), StandardCharsets.UTF_8);
        } catch (IOException | SecurityException e) {
            return null;
        } finally {
            claim.delete();
        }
    }
}
