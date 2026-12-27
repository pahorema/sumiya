package sumiya;

import java.io.IOException;
import java.io.InterruptedIOException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CancellationException;
import java.util.concurrent.TimeoutException;
import org.json.JSONObject;

/** An error this side raises itself, and how any error is told to the application. */
final class Failure extends RuntimeException {
    private static final int LENGTH = 600;
    private static final int FRAMES = 8;
    private final String stage;

    Failure(String stage, String message) {
        super(message);
        this.stage = stage;
    }

    /** The site wants a person to look at a page. */
    static final class Challenge extends IOException {
        final String url;

        Challenge(String url) {
            super("the site asks for a manual check (Cloudflare or a similar service)");
            this.url = url;
        }
    }

    /** The server is on this computer, where a container cannot connect to. */
    static final class Nearby extends IOException {
        Nearby(IOException cause) {
            super("the server is on this computer, out of reach for the extension", cause);
        }
    }

    /** The extension tried to open an embedded browser, which does not exist here. */
    static final class Browser extends UnsupportedOperationException {
        Browser() {
            super("the extension needs an embedded browser");
        }
    }

    static final class Status extends IOException {
        final int code;
        final long retryAfter;

        Status(okhttp3.Response response) {
            super("HTTP " + response.code());
            code = response.code();
            retryAfter = Network.retryAfter(response);
        }

        Status(eu.kanade.tachiyomi.network.HttpException failure, String url, long started) {
            super(failure.getMessage(), failure);
            code = failure.getCode();
            retryAfter = Network.retryAfter(code, url, started, false);
        }
    }

    static JSONObject cancelled() {
        return new JSONObject().put("stage", "cancelled").put("message", "cancelled").put("class", "");
    }

    static JSONObject describe(Throwable top, String operation) {
        return describe(top, operation, null);
    }

    static JSONObject describe(Throwable top, String operation, Task task) {
        print(top);
        var chain = chain(top);
        Throwable root = chain.get(chain.size() - 1);
        var out = new JSONObject();
        String stage = null;
        for (Throwable t : chain) {
            Integer code = status(t);
            if (t instanceof Challenge c) {
                stage = "challenge";
                out.put("url", c.url);
            } else if (t instanceof Browser) {
                stage = "browser";
            } else if (t instanceof Nearby) {
                stage = "nearby";
            } else if (t instanceof Failure f) {
                stage = f.stage;
            } else if (code != null) {
                stage = "http";
                out.put("status", code.intValue());
                if (code == 429 || code == 503) {
                    long wait = t instanceof Status s ? s.retryAfter : sitePause(task, code);
                    if (wait > 0) {
                        out.put("retry_after", wait);
                    }
                }
            } else if (t instanceof SecurityException) {
                stage = switch (operation) {
                    case "verify", "convert", "load" -> "integrity";
                    default -> "unsupported";
                };
            }
            if (stage != null) {
                root = t;
                break;
            }
        }
        if (stage == null) {
            stage = stage(top, root, operation.equals("load"));
        }
        String message = root.getMessage() == null ? "" : root.getMessage();
        // An initialiser that failed once, or was interrupted, stays failed in this process.
        if (chain.stream().anyMatch(t -> t instanceof NoClassDefFoundError || t instanceof ExceptionInInitializerError)) {
            out.put("restart", true);
        }
        return out.put("stage", stage)
            .put("class", root.getClass().getName())
            .put("message", message.substring(0, Math.min(message.length(), LENGTH)));
    }

    // HttpException from a source's own coroutine carries the status but not the URL.
    private static long sitePause(Task task, int code) {
        if (task == null || task.site == null) {
            return 0;
        }
        try {
            return Network.retryAfter(code, task.site.getBaseUrl(), task.started, true);
        } catch (RuntimeException e) {
            // A broken source must not prevent reporting the original failure.
            return 0;
        }
    }

    private static List<Throwable> chain(Throwable top) {
        var chain = new ArrayList<Throwable>();
        for (Throwable t = top; t != null && chain.size() < 12 && !chain.contains(t); t = t.getCause()) {
            chain.add(t);
        }
        return chain;
    }

    static void print(Throwable top) {
        for (Throwable t : chain(top)) {
            System.out.println(t);
            for (var frame : Arrays.asList(t.getStackTrace()).subList(0, Math.min(FRAMES, t.getStackTrace().length))) {
                System.out.println("    " + frame);
            }
        }
    }

    private static String stage(Throwable top, Throwable root, boolean loading) {
        if (loading) {
            return root instanceof IOException ? "network" : "load";
        }
        String name = root.getClass().getName();
        String text = String.valueOf(root.getMessage()).toLowerCase(java.util.Locale.ROOT);
        if (text.contains("webview cannot be initialized")) {
            return "browser";
        }
        if (text.contains("cloudflare") || text.contains("webview") || text.contains("captcha")) {
            return "challenge";
        }
        if (root instanceof TimeoutException || root instanceof InterruptedIOException
            || name.endsWith("TimeoutCancellationException")) {
            return "timeout";
        }
        if (root instanceof CancellationException || root instanceof InterruptedException) {
            return "cancelled";
        }
        if (root instanceof IOException) {
            return "network";
        }
        if (root instanceof LinkageError || top instanceof LinkageError || root instanceof ReflectiveOperationException) {
            return "incompatible";
        }
        if (root instanceof UnsupportedOperationException) {
            return "unsupported";
        }
        // Raised on purpose with a text for the reader, unlike a slip while parsing.
        boolean plain = root.getClass() == Exception.class || root.getClass() == RuntimeException.class
            || root.getClass() == Error.class || root.getClass() == IllegalStateException.class;
        return plain && root.getMessage() != null ? "message" : "answer";
    }

    /** The HTTP status in an exception of the host or of an extension's own library. */
    private static Integer status(Throwable t) {
        if (t instanceof Status s) {
            return s.code;
        }
        if (t instanceof eu.kanade.tachiyomi.network.HttpException e) {
            return e.getCode();
        }
        if (t.getClass().getSimpleName().contains("Http")) {
            for (String getter : new String[] {"getCode", "code", "getStatusCode"}) {
                try {
                    if (t.getClass().getMethod(getter).invoke(t) instanceof Integer code) {
                        return code;
                    }
                } catch (ReflectiveOperationException | RuntimeException e) {
                    // Another kind of exception with a similar name.
                }
            }
        }
        return null;
    }
}
