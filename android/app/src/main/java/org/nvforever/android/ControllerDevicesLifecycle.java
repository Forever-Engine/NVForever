package org.nvforever.android;

/** Pure-Java lifecycle state for {@link ControllerDevices} (idempotent close and reset generation). */
final class ControllerDevicesLifecycle {
    private boolean changed = true;
    private boolean closed;
    private long resetGeneration;

    synchronized boolean isClosed() {
        return closed;
    }

    synchronized void markChanged() {
        changed = true;
    }

    synchronized void cancelHeldInput() {
        resetGeneration++;
        changed = true;
    }

    /** Marks closed once and returns true only on the first close transition. */
    synchronized boolean closeOnce() {
        if (closed) return false;
        closed = true;
        cancelHeldInput();
        return true;
    }

    synchronized SnapshotDecision takeSnapshot(boolean hasManager) {
        if (!changed) return null;
        changed = false;
        return new SnapshotDecision(resetGeneration, !closed && hasManager);
    }

    synchronized void retrySnapshot() {
        changed = true;
    }

    static final class SnapshotDecision {
        final long resetGeneration;
        final boolean queryDevices;

        SnapshotDecision(long resetGeneration, boolean queryDevices) {
            this.resetGeneration = resetGeneration;
            this.queryDevices = queryDevices;
        }
    }
}
