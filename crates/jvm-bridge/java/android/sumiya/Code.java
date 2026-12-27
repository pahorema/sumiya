package sumiya;

import dalvik.system.InMemoryDexClassLoader;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.URL;
import java.net.URLConnection;
import java.net.URLStreamHandler;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.Enumeration;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

/**
 * What an extension sees of our classes. A loader asks its parent first, and extensions bring
 * versions of their own of some libraries: this parent keeps quiet about those.
 */
final class Code extends ClassLoader {
    private final Set<String> theirs;
    private final Map<String, byte[]> files;

    private Code(Set<String> theirs, Map<String, byte[]> files) {
        super(Host.class.getClassLoader());
        this.theirs = theirs;
        this.files = files;
    }

    static ClassLoader open(ByteBuffer[] dex, String libraries, Map<String, byte[]> files) {
        var theirs = new HashSet<String>();
        for (var one : dex) {
            classes(one.duplicate().order(ByteOrder.LITTLE_ENDIAN), theirs);
        }
        return new InMemoryDexClassLoader(dex, libraries, new Code(theirs, files));
    }

    /** The names of the classes a DEX file defines. */
    private static void classes(ByteBuffer dex, Set<String> out) {
        int strings = dex.getInt(0x3c);
        int types = dex.getInt(0x44);
        int count = dex.getInt(0x60);
        int definitions = dex.getInt(0x64);
        for (int i = 0; i < count; i++) {
            int type = dex.getInt(definitions + i * 32);
            int text = dex.getInt(strings + dex.getInt(types + type * 4) * 4);
            // The length in characters comes first, seven bits at a time.
            while (dex.get(text++) < 0) {}
            int end = text;
            while (dex.get(end) != 0) {
                end++;
            }
            // Lcom/example/Name; is com.example.Name.
            byte[] name = new byte[end - text - 2];
            for (int at = 0; at < name.length; at++) {
                byte b = dex.get(text + 1 + at);
                name[at] = b == '/' ? (byte) '.' : b;
            }
            out.add(new String(name, StandardCharsets.UTF_8));
        }
    }

    @Override
    protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
        if (theirs.contains(name)) {
            // Unless the system has it.
            return Class.forName(name, false, Object.class.getClassLoader());
        }
        return super.loadClass(name, resolve);
    }

    @Override
    protected URL findResource(String name) {
        byte[] bytes = files.get(name);
        if (bytes == null) {
            return null;
        }
        try {
            return new URL("package", null, -1, "/" + name, new URLStreamHandler() {
                @Override
                protected URLConnection openConnection(URL url) {
                    return new URLConnection(url) {
                        @Override
                        public void connect() {}

                        @Override
                        public InputStream getInputStream() {
                            return new ByteArrayInputStream(bytes);
                        }
                    };
                }
            });
        } catch (IOException e) {
            return null;
        }
    }

    @Override
    protected Enumeration<URL> findResources(String name) {
        var found = findResource(name);
        return found == null
            ? Collections.<URL>emptyEnumeration()
            : Collections.enumeration(Collections.singleton(found));
    }

    @Override
    public URL getResource(String name) {
        var own = findResource(name);
        return own == null ? super.getResource(name) : own;
    }
}
