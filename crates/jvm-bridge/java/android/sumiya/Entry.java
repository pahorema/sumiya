package sumiya;

import android.app.Application;
import android.content.Context;
import java.io.DataInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.function.Function;

/**
 * Where ExtensionService enters, by name: these classes and its own never meet. It gives the two
 * pipes, the package of the extension, and a function that asks the application for what an
 * isolated process cannot do itself (see {@link Away}).
 */
public final class Entry {
    private static final int LIMIT = 8 << 20;

    private Entry() {}

    public static void serve(Application context, InputStream input, OutputStream output, byte[] code,
        String libraries, Function<Object[], Object> application) throws IOException {
        Away.application = application;
        Compat.context = new Home(context);
        Compat.code = code;
        Compat.libraries = libraries;
        var frames = new Frames(new DataInputStream(input), output);
        // How to start a JVM: it concerns the other systems.
        frames.receive();
        Host.pipe = frames;
        Host.serve("");
    }

    /** Two little-endian lengths, a JSON head and a raw body, as in protocol.rs. */
    private static final class Frames implements Host.Pipe {
        private final DataInputStream input;
        private final OutputStream output;
        private final ByteBuffer sizes = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN);

        Frames(DataInputStream input, OutputStream output) {
            this.input = input;
            this.output = output;
        }

        @Override
        public byte[] receive() {
            try {
                int head = Integer.reverseBytes(input.readInt());
                int body = Integer.reverseBytes(input.readInt());
                if (head < 0 || head > LIMIT || body != 0) {
                    return null;
                }
                byte[] frame = new byte[head];
                input.readFully(frame);
                return frame;
            } catch (IOException e) {
                // The application is gone.
                return null;
            }
        }

        @Override
        public synchronized void send(byte[] head, byte[] body, int length) {
            sizes.clear();
            sizes.putInt(head.length).putInt(length);
            try {
                output.write(sizes.array());
                output.write(head);
                output.write(body, 0, length);
            } catch (IOException e) {
                // Nobody listens any more; the next receive() says so.
            }
        }
    }

    /** The application extensions ask for. Its preferences are kept by ours. */
    static final class Home extends Application {
        Home(Context real) {
            attachBaseContext(real);
        }

        @Override
        public Context getApplicationContext() {
            return this;
        }

        @Override
        public android.content.SharedPreferences getSharedPreferences(String name, int mode) {
            return Preferences.of(name);
        }

        @Override
        public boolean deleteSharedPreferences(String name) {
            return Preferences.of(name).edit().clear().commit();
        }
    }
}
