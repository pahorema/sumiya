import com.android.apksig.ApkSigner;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.PrivateKey;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

/**
 * Makes a signed Android package with one class, as repositories publish them:
 * {@code classes.dex keys.p12 package version entry out.apk}. Prints the fingerprint of the
 * certificate.
 */
final class Package {
    private static final String ANDROID = "http://schemas.android.com/apk/res/android";
    private static final int VERSION_CODE = 0x0101021b;
    private static final int VERSION_NAME = 0x0101021c;
    private static final int NAME = 0x01010003;
    private static final int VALUE = 0x01010024;
    private static final int MIN_SDK = 0x0101020c;

    public static void main(String[] args) throws Exception {
        var plain = new File(args[5] + ".plain");
        try (var zip = new ZipOutputStream(Files.newOutputStream(plain.toPath()))) {
            zip.putNextEntry(new ZipEntry("AndroidManifest.xml"));
            zip.write(manifest(args[2], Integer.parseInt(args[3]), args[4]));
            zip.putNextEntry(new ZipEntry("classes.dex"));
            zip.write(Files.readAllBytes(Path.of(args[0])));
        }
        char[] word = "fixture".toCharArray();
        var keys = KeyStore.getInstance("PKCS12");
        try (var in = new FileInputStream(args[1])) {
            keys.load(in, word);
        }
        var certificate = (X509Certificate) keys.getCertificate("fixture");
        var signer = new ApkSigner.SignerConfig.Builder(
            "fixture", (PrivateKey) keys.getKey("fixture", word), List.of(certificate)).build();
        new ApkSigner.Builder(List.of(signer)).setInputApk(plain).setOutputApk(new File(args[5]))
            .setV1SigningEnabled(true).setV2SigningEnabled(true).build().sign();
        System.out.print(HexFormat.of().formatHex(
            MessageDigest.getInstance("SHA-256").digest(certificate.getEncoded())));
    }

    // ── The binary form of XML ──

    private record Attribute(String space, String name, String text, int number) {}

    /** The strings with a resource number come first: the numbers are listed in the same order. */
    private static final List<String> STRINGS = new ArrayList<>(List.of("versionCode", "versionName", "name", "value", "minSdkVersion"));

    private static int string(String text) {
        if (text == null) {
            return -1;
        }
        if (!STRINGS.contains(text)) {
            STRINGS.add(text);
        }
        return STRINGS.indexOf(text);
    }

    private static byte[] manifest(String name, int version, String entry) throws Exception {
        var nodes = new ByteArrayOutputStream();
        nodes.write(node(0x0100, string("android"), string(ANDROID)));
        nodes.write(start("manifest", new Attribute(ANDROID, "versionCode", null, version),
            new Attribute(ANDROID, "versionName", "1.4." + version, 0), new Attribute(null, "package", name, 0)));
        nodes.write(start("uses-sdk", new Attribute(ANDROID, "minSdkVersion", null, 21)));
        nodes.write(node(0x0103, -1, string("uses-sdk")));
        nodes.write(start("application"));
        nodes.write(start("meta-data", new Attribute(ANDROID, "name", "tachiyomi.extension.class", 0),
            new Attribute(ANDROID, "value", entry, 0)));
        for (String end : List.of("meta-data", "application", "manifest")) {
            nodes.write(node(0x0103, -1, string(end)));
        }
        nodes.write(node(0x0101, string("android"), string(ANDROID)));

        var text = new ByteArrayOutputStream();
        var places = room(4 * STRINGS.size());
        for (String each : STRINGS) {
            places.putInt(text.size());
            text.write(room(2).putShort((short) each.length()).array());
            text.write(each.getBytes(StandardCharsets.UTF_16LE));
            text.write(new byte[2]);
        }
        text.write(new byte[-text.size() & 3]);
        int begin = 28 + places.capacity();
        var pool = head(0x0001, 28, begin + text.size());
        pool.write(room(20).putInt(STRINGS.size()).putInt(0).putInt(0).putInt(begin).putInt(0).array());
        pool.write(places.array());
        text.writeTo(pool);

        var numbers = head(0x0180, 8, 28);
        numbers.write(room(20).putInt(VERSION_CODE).putInt(VERSION_NAME).putInt(NAME).putInt(VALUE).putInt(MIN_SDK)
            .array());
        var out = head(0x0003, 8, 8 + pool.size() + numbers.size() + nodes.size());
        pool.writeTo(out);
        numbers.writeTo(out);
        nodes.writeTo(out);
        return out.toByteArray();
    }

    private static ByteBuffer room(int size) {
        return ByteBuffer.allocate(size).order(ByteOrder.LITTLE_ENDIAN);
    }

    private static ByteArrayOutputStream head(int kind, int head, int size) throws Exception {
        var out = new ByteArrayOutputStream();
        out.write(room(8).putShort((short) kind).putShort((short) head).putInt(size).array());
        return out;
    }

    private static byte[] node(int kind, int first, int second) throws Exception {
        var out = head(kind, 16, 24);
        out.write(room(16).putInt(1).putInt(-1).putInt(first).putInt(second).array());
        return out.toByteArray();
    }

    private static byte[] start(String name, Attribute... all) throws Exception {
        var out = head(0x0102, 16, 36 + 20 * all.length);
        out.write(room(28).putInt(1).putInt(-1).putInt(-1).putInt(string(name)).putShort((short) 20)
            .putShort((short) 20).putShort((short) all.length).putShort((short) 0).putInt(0).array());
        for (var a : all) {
            boolean text = a.text != null;
            int value = text ? string(a.text) : a.number;
            out.write(room(20).putInt(string(a.space)).putInt(string(a.name)).putInt(text ? value : -1)
                .putShort((short) 8).put((byte) 0).put((byte) (text ? 3 : 16)).putInt(value).array());
        }
        return out.toByteArray();
    }
}
