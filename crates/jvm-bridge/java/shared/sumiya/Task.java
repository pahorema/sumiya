package sumiya;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CancellationException;
import java.util.concurrent.atomic.AtomicBoolean;
import kotlin.coroutines.Continuation;
import kotlinx.coroutines.BuildersKt;
import kotlinx.coroutines.CompletableJob;
import kotlinx.coroutines.SupervisorKt;

/** One request being worked on, and the ways to stop it. */
final class Task {
    /** A cancelled task should be gone after this long. */
    private static final long PATIENCE = 60_000_000_000L;

    interface Suspend<T> {
        Object invoke(Continuation<? super T> next);
    }

    final long id;
    final long started = System.nanoTime();
    eu.kanade.tachiyomi.source.online.HttpSource site;
    // A failing page must not take the other pages with it.
    private final CompletableJob job = SupervisorKt.SupervisorJob(null);
    private final AtomicBoolean answered = new AtomicBoolean();
    private final Set<Thread> running = new HashSet<>();
    private final List<Runnable> stops = new ArrayList<>();
    private volatile long stopped;
    /** When something last came of it. */
    private volatile long alive = started;

    Task(long id) {
        this.id = id;
    }

    /** Run a suspend function here. Cancelling the task cancels the coroutine. */
    <T> T await(Suspend<T> block) throws InterruptedException {
        check();
        return BuildersKt.runBlocking(job, (scope, next) -> block.invoke(next));
    }

    synchronized void enter() {
        running.add(Thread.currentThread());
        check();
    }

    synchronized void leave() {
        running.remove(Thread.currentThread());
        // An interruption meant for this task must not reach the next one.
        Thread.interrupted();
    }

    /** Something to call if the task is cancelled, such as an open connection's end. */
    synchronized void onCancel(Runnable stop) {
        if (cancelled()) {
            stop.run();
        } else {
            stops.add(stop);
        }
    }

    boolean cancelled() {
        return stopped != 0;
    }

    void check() {
        if (cancelled()) {
            throw new CancellationException();
        }
    }

    /** Whether the caller may send the only answer. */
    boolean answer() {
        return answered.compareAndSet(false, true);
    }

    /** Returns whether nobody had answered yet: then the caller has to. */
    boolean cancel() {
        // Before the task notices, or it would answer that it was interrupted.
        boolean first = answer();
        synchronized (this) {
            if (stopped == 0) {
                stopped = Math.max(1, System.nanoTime());
            }
            job.cancel(null);
            stops.forEach(Runnable::run);
            stops.clear();
            running.forEach(Thread::interrupt);
        }
        return first;
    }

    boolean stuck(long now) {
        return cancelled() && now - stopped > PATIENCE;
    }

    void progress() {
        alive = System.nanoTime();
    }

    long alive() {
        return alive;
    }
}
