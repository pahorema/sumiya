package sumiya;

import java.io.FileDescriptor;
import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.SocketTimeoutException;
import java.net.UnknownHostException;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Function;

/**
 * What the application does in the place of this process, which has no network and no files.
 * Connections come back open; what goes over them, TLS included, is only known here.
 */
final class Away {
    static Function<Object[], Object> application;

    private Away() {}

    private static Object ask(Object... what) throws IOException {
        Object answer = application.apply(what);
        if (answer instanceof String refusal) {
            throw switch (refusal) {
                case "nearby" -> new Failure.Nearby(null);
                case "timeout" -> new SocketTimeoutException("connect timed out");
                default -> new IOException(refusal);
            };
        }
        return answer;
    }

    static List<InetAddress> resolve(String host) throws UnknownHostException {
        try {
            var found = new ArrayList<InetAddress>();
            for (byte[] address : (byte[][]) ask("resolve", host)) {
                found.add(InetAddress.getByAddress(host, address));
            }
            if (!found.isEmpty()) {
                return found;
            }
        } catch (IOException e) {
            var unknown = new UnknownHostException(host + ": " + e.getMessage());
            unknown.initCause(e);
            throw unknown;
        }
        throw new UnknownHostException(host);
    }

    /** Whoever holds the answer keeps the connection open. */
    static AutoCloseable connect(InetSocketAddress to, int timeout, FileDescriptor[] out) throws IOException {
        var made = (Object[]) ask("connect", to.getAddress().getAddress(), to.getPort(), timeout);
        out[0] = (FileDescriptor) made[1];
        return (AutoCloseable) made[0];
    }

    static String agent() throws IOException {
        return new String((byte[]) ask("agent"), java.nio.charset.StandardCharsets.UTF_8);
    }

    static String run(long page, String script) throws IOException {
        byte[] value = (byte[]) ask("run", page, script.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        return new String(value, java.nio.charset.StandardCharsets.UTF_8);
    }

    static void leave(long page) throws IOException {
        ask("leave", page);
    }

    static byte[] read(String name) throws IOException {
        return (byte[]) ask("read", name);
    }

    static void write(String name, byte[] bytes) throws IOException {
        ask("write", name, bytes);
    }
}
