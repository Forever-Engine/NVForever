package org.nvforever.android;

/** Pure-Java unit tests for ControllerDevicesLifecycle (idempotent close and null manager handling). */
public final class ControllerDevicesTest {
    private static int checks = 0;

    private static void check(boolean condition, String detail) {
        checks++;
        if (!condition) throw new AssertionError("FAILED: " + detail);
    }

    public static void main(String[] args) {
        // Initial snapshot with active manager queries devices once.
        ControllerDevicesLifecycle active = new ControllerDevicesLifecycle();
        check(!active.isClosed(), "starts open");
        ControllerDevicesLifecycle.SnapshotDecision first = active.takeSnapshot(true);
        check(first != null && first.queryDevices && first.resetGeneration == 0, "first active snapshot queries devices");
        check(active.takeSnapshot(true) == null, "unchanged snapshot returns null");

        // Null manager suppresses device queries while preserving reset generation.
        ControllerDevicesLifecycle noManager = new ControllerDevicesLifecycle();
        ControllerDevicesLifecycle.SnapshotDecision nullInitial = noManager.takeSnapshot(false);
        check(nullInitial != null && !nullInitial.queryDevices && nullInitial.resetGeneration == 0, "null manager initial snapshot");
        noManager.cancelHeldInput();
        ControllerDevicesLifecycle.SnapshotDecision nullReset = noManager.takeSnapshot(false);
        check(nullReset != null && !nullReset.queryDevices && nullReset.resetGeneration == 1, "null manager preserves reset generation");
        check(noManager.closeOnce(), "first close on null-manager lifecycle transitions once");
        check(!noManager.closeOnce(), "repeated close on null-manager lifecycle is a no-op");

        // First close increments resetGeneration once and marks changed; repeated close is strictly a no-op.
        check(active.closeOnce(), "first close returns true");
        check(active.isClosed(), "marked closed after first close");
        ControllerDevicesLifecycle.SnapshotDecision afterClose = active.takeSnapshot(true);
        check(afterClose != null && !afterClose.queryDevices && afterClose.resetGeneration == 1,
            "first close publishes one reset snapshot with queryDevices=false");

        // Repeated close must NOT increment resetGeneration, mark changed, or trigger unregistration again.
        check(!active.closeOnce(), "second close returns false");
        check(!active.closeOnce(), "third close returns false");
        check(active.takeSnapshot(true) == null, "repeated close does not mark changed");

        // Verify resetGeneration did not advance on repeated closes even if caller later marks changed.
        active.markChanged();
        ControllerDevicesLifecycle.SnapshotDecision postRepeated = active.takeSnapshot(true);
        check(postRepeated != null && !postRepeated.queryDevices && postRepeated.resetGeneration == 1,
            "repeated close did not increment resetGeneration");

        // Retry restores pending snapshot flag without advancing generation.
        active.retrySnapshot();
        ControllerDevicesLifecycle.SnapshotDecision retried = active.takeSnapshot(true);
        check(retried != null && !retried.queryDevices && retried.resetGeneration == 1,
            "retrySnapshot re-emits current resetGeneration");

        System.out.println("ControllerDevicesTest: PASS (" + checks + " checks)");
    }
}
