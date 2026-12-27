package sumiya;

import java.io.OutputStream;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.LockSupport;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Serves requests until the application closes the pipe. One process hosts one extension.
 * The protocol is described in protocol.rs; frames are read and written by worker.rs.
 */
public final class Host {
    /** The next frame, or null once the application is gone. */
    private static native byte[] receive();

    /** One frame: a JSON head and the first `length` bytes of a body. */
    private static native void send(byte[] head, byte[] body, int length);

    /** Where frames come from and go to. On a computer that is worker.rs. */
    interface Pipe {
        byte[] receive();

        void send(byte[] head, byte[] body, int length);
    }

    static Pipe pipe = new Pipe() {
        @Override
        public byte[] receive() {
            return Host.receive();
        }

        @Override
        public void send(byte[] head, byte[] body, int length) {
            Host.send(head, body, length);
        }
    };

    private static final long GRACE = 3_000_000_000L;
    private static final byte[] NOTHING = new byte[0];
    private static final Map<Long, Task> tasks = new ConcurrentHashMap<>();
    private static final AtomicInteger serial = new AtomicInteger();
    static final ExecutorService threads = Executors.newCachedThreadPool(work -> {
        var thread = new Thread(work, "request-" + serial.incrementAndGet());
        thread.setDaemon(true);
        return thread;
    });
    private static volatile Extension extension;

    private Host() {}

    public static void serve(String home) {
        // Whatever an extension or a library prints becomes a log line, never a frame.
        System.setOut(new PrintStream(new Lines(), true));
        System.setErr(System.out);
        Compat.prepare(home);
        threads.execute(Network::warm);
        for (byte[] frame; (frame = pipe.receive()) != null; ) {
            var request = new JSONObject(new String(frame, StandardCharsets.UTF_8));
            long id = request.getLong("id");
            switch (request.getString("op")) {
                case "ping" -> reply(id, health());
                case "cancel" -> {
                    var task = tasks.get(id);
                    if (task != null && task.cancel()) {
                        send(new JSONObject().put("id", id).put("error", Failure.cancelled()), NOTHING, 0);
                    }
                }
                case "quit" -> {
                    finish(id);
                    // Threads of the extension may still run: nobody waits for them.
                    Runtime.getRuntime().exit(0);
                }
                default -> start(id, request);
            }
        }
        // The application ended without saying goodbye: keep what was already changed.
        tasks.values().forEach(Task::cancel);
        try {
            Compat.flush();
        } catch (Exception e) {
            e.printStackTrace();
        }
    }

    private static void finish(long id) {
        tasks.values().forEach(Task::cancel);
        JSONObject answer = new JSONObject().put("id", id);
        try {
            Compat.flush();
            answer.put("ok", new JSONObject());
        } catch (Throwable e) {
            answer.put("error", Failure.describe(e, false));
        }
        send(answer, NOTHING, 0);
    }

    private static JSONObject health() {
        var runtime = Runtime.getRuntime();
        long now = System.nanoTime();
        return new JSONObject()
            .put("used", runtime.totalMemory() - runtime.freeMemory())
            .put("heap", runtime.totalMemory())
            .put("tasks", tasks.size())
            .put("stuck", tasks.values().stream().filter(t -> t.stuck(now)).count());
    }

    private static void start(long id, JSONObject request) {
        var task = new Task(id);
        tasks.put(id, task);
        threads.execute(() -> {
            JSONObject answer = new JSONObject().put("id", id);
            byte[] body = NOTHING;
            boolean loading = request.getString("op").equals("load");
            try {
                task.enter();
                var result = answer(task, request);
                body = result.body;
                answer.put("ok", result.head);
            } catch (Throwable e) {
                answer.put("error", Failure.describe(e, loading));
            } finally {
                task.leave();
                tasks.remove(id, task);
            }
            if (task.answer()) {
                send(answer, body, body.length);
            }
        });
    }

    record Result(JSONObject head, byte[] body) {
        Result(JSONObject head) {
            this(head, NOTHING);
        }
    }

    private static Result answer(Task task, JSONObject request) throws Exception {
        String op = request.getString("op");
        switch (op) {
            case "verify", "convert" -> {
                return new Result(Compat.inspect(op, request));
            }
            case "load" -> {
                Compat.start();
                if (extension == null) {
                    extension = Extension.load(request);
                }
                Compat.flush();
                return new Result(new JSONObject().put("sources", extension.describe()));
            }
            case "trim" -> {
                System.gc();
                return new Result(new JSONObject());
            }
            default -> {
                var loaded = extension;
                if (loaded == null) {
                    throw new Failure("invalid", "no extension has been loaded");
                }
                Thread.currentThread().setContextClassLoader(loaded.loader());
                return loaded.answer(task, op, request);
            }
        }
    }

    /**
     * An extension tried to open a browser, usually by posting that to the main thread,
     * and may now wait for it until it gives up. Tasks that show no sign of life soon
     * afterwards end with this explanation.
     */
    static void stranded(Failure.Browser error) {
        JSONObject reason = Failure.describe(error, false);
        long since = System.nanoTime();
        threads.execute(() -> {
            LockSupport.parkNanos(GRACE);
            for (var task : tasks.values()) {
                if (task.alive() < since && task.cancel()) {
                    send(new JSONObject().put("id", task.id).put("error", reason), NOTHING, 0);
                }
            }
        });
    }

    static void event(Task task, JSONObject head, byte[] body, int length) {
        if (!task.cancelled()) {
            send(head.put("id", task.id), body, length);
        }
    }

    static void event(Task task, JSONObject head) {
        event(task, head, NOTHING, 0);
    }

    private static void reply(long id, JSONObject ok) {
        send(new JSONObject().put("id", id).put("ok", ok), NOTHING, 0);
    }

    private static void send(JSONObject head, byte[] body, int length) {
        pipe.send(head.toString().getBytes(StandardCharsets.UTF_8), body, length);
    }

    /** Turns printed text into log frames, a bounded number of them. */
    private static final class Lines extends OutputStream {
        private static final int WIDTH = 2000;
        private static final int BURST = 200;
        private static final long WINDOW = 10_000_000_000L;
        private final byte[] line = new byte[WIDTH];
        private int length;
        private int sent;
        private long since = System.nanoTime();

        @Override
        public synchronized void write(int b) {
            if (b != '\n') {
                if (length < WIDTH && b != '\r') {
                    line[length++] = (byte) b;
                }
                return;
            }
            long now = System.nanoTime();
            if (now - since > WINDOW) {
                since = now;
                sent = 0;
            }
            if (length > 0 && sent++ < BURST) {
                String text = new String(line, 0, length, StandardCharsets.UTF_8);
                send(new JSONObject().put("id", 0).put("log", text), NOTHING, 0);
            }
            length = 0;
        }

        @Override
        public synchronized void write(byte[] bytes, int from, int count) {
            for (int i = from; i < from + count; i++) {
                write(bytes[i]);
            }
        }
    }

    static JSONArray array(Iterable<?> items) {
        var out = new JSONArray();
        items.forEach(out::put);
        return out;
    }
}
