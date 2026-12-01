package android.app;

import android.os.Binder;

// Compile-only declaration. The Guest framework supplies the Binder listener.
public abstract class TaskStackListener extends Binder {
    public void onTaskRemoved(int taskId) {}
}
