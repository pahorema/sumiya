package sumiya;

import android.app.Application;
import android.os.Handler;
import android.os.Looper;
import eu.kanade.tachiyomi.network.NetworkHelper;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.Locale;
import java.util.TreeMap;
import java.util.zip.ZipInputStream;
import kotlin.Unit;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonKt;
import kotlinx.serialization.protobuf.ProtoBuf;
import org.json.JSONObject;
import uy.kohesive.injekt.api.KoinRegistrar;

/** What extensions find around them. Android itself is here; this adds what Mihon gives them. */
final class Compat {
    private static final long UNPACKED = 128L << 20;

    static Application context;
    static byte[] code;
    static String libraries;
    private static NetworkHelper network;

    private Compat() {}

    static void prepare(String folder) {
        Locale.setDefault(Locale.ENGLISH);
        new Handler(Looper.getMainLooper()).post(Compat::loop);
    }

    /** Go on when something an extension posted fails: it would end the process. */
    private static void loop() {
        while (true) {
            try {
                Looper.loop();
                return;
            } catch (Throwable e) {
                Failure.print(e);
                for (var frame : e.getStackTrace()) {
                    // The system gives isolated processes no browser. Saying so beats waiting.
                    if (frame.getClassName().startsWith("android.webkit.")) {
                        Host.stranded(new Failure.Browser());
                        break;
                    }
                }
            }
        }
    }

    static synchronized void start() {
        if (network != null) {
            return;
        }
        network = new NetworkHelper(new CookieContext(context));
        KoinRegistrar.put(Application.class, context);
        KoinRegistrar.put(android.content.Context.class, context);
        KoinRegistrar.put(NetworkHelper.class, network);
        KoinRegistrar.put(Json.class, JsonKt.Json(Json.Default, builder -> {
            builder.setIgnoreUnknownKeys(true);
            builder.setExplicitNulls(false);
            return Unit.INSTANCE;
        }));
        KoinRegistrar.put(ProtoBuf.class, ProtoBuf.Default);
    }

    static Application context() {
        return context;
    }

    static NetworkHelper helper() {
        return network;
    }

    static void flush() throws IOException {
        Preferences.flush();
    }

    /** The application says it when it refuses a connection. */
    static boolean nearby(String host) {
        return false;
    }

    static JSONObject inspect(String op, JSONObject request) {
        throw new Failure("unsupported", "the system checks packages here");
    }

    /** The code of the extension, never written anywhere. */
    static ClassLoader open(JSONObject request) throws IOException {
        var dex = new TreeMap<Integer, ByteBuffer>();
        var others = new java.util.HashMap<String, byte[]>();
        long left = UNPACKED;
        byte[] buffer = new byte[1 << 16];
        try (var zip = new ZipInputStream(new ByteArrayInputStream(code))) {
            for (var entry = zip.getNextEntry(); entry != null; entry = zip.getNextEntry()) {
                String name = entry.getName();
                if (entry.isDirectory() || name.startsWith("res/") || name.startsWith("META-INF/")
                    || name.equals("resources.arsc")) {
                    continue;
                }
                var out = new java.io.ByteArrayOutputStream();
                for (int read; (read = zip.read(buffer)) > 0; ) {
                    left -= read;
                    if (left < 0) {
                        throw new Failure("load", "the package is too large");
                    }
                    out.write(buffer, 0, read);
                }
                if (name.matches("classes\\d*\\.dex")) {
                    String number = name.substring(7, name.length() - 4);
                    dex.put(number.isEmpty() ? 1 : Integer.parseInt(number), ByteBuffer.wrap(out.toByteArray()));
                } else {
                    others.put(name, out.toByteArray());
                }
            }
        }
        if (dex.isEmpty()) {
            throw new Failure("load", "no code in the package");
        }
        code = null;
        return Code.open(dex.values().toArray(new ByteBuffer[0]), libraries, others);
    }
}
