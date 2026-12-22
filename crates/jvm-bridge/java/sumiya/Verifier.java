package sumiya;

import com.android.apksig.ApkVerifier;
import com.googlecode.d2j.dex.Dex2jar;
import com.googlecode.d2j.reader.MultiDexFileReader;
import com.googlecode.dex2jar.tools.BaksmaliBaseDexExceptionHandler;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.security.MessageDigest;
import java.util.Collections;
import java.util.HashSet;
import java.util.HexFormat;
import java.util.List;
import java.util.Locale;
import java.util.Objects;
import java.util.Set;
import java.util.jar.Attributes;
import java.util.jar.JarEntry;
import java.util.jar.JarFile;
import java.util.jar.JarOutputStream;
import java.util.zip.ZipFile;
import javax.xml.XMLConstants;
import javax.xml.parsers.DocumentBuilderFactory;
import org.json.JSONObject;
import org.w3c.dom.Element;
import suwayomi.tachidesk.manga.impl.util.BytecodeEditor;
import suwayomi.tachidesk.manga.impl.util.PackageTools;

/**
 * Decides whether a downloaded package is what the repository signed. No code of the
 * package runs here.
 */
final class Verifier {
    private static final long UNPACKED = 128L << 20;
    private static final Set<String> LIBRARIES = Set.of("1.4", "1.5", "1.6");
    private static final Set<String> SIGNATURE =
        Set.of("META-INF/MANIFEST.MF", "META-INF/CERT.SF", "META-INF/CERT.RSA");

    private Verifier() {}

    /** Check the APK and, when the repository publishes one, the JAR made from it. */
    static JSONObject verify(JSONObject request) throws Exception {
        try {
            String classes = apk(request, Path.of(request.getString("apk")));
            if (!request.isNull("jar")) {
                jar(request, Path.of(request.getString("jar")), classes);
            }
            return new JSONObject().put("classes", classes);
        } catch (IOException e) {
            throw new SecurityException("the package cannot be read: " + e, e);
        }
    }

    private static boolean signedBy(JSONObject request, byte[] certificate) throws Exception {
        String key = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(certificate));
        return key.equalsIgnoreCase(request.getString("key"));
    }

    private static String apk(JSONObject request, Path apk) throws Exception {
        var result = new ApkVerifier.Builder(apk.toFile()).build().verify();
        if (!result.isVerified() || result.getSignerCertificates().size() != 1
            || !(result.isVerifiedUsingV2Scheme() || result.isVerifiedUsingV3Scheme())) {
            throw new SecurityException("the APK needs one valid v2 or v3 signature");
        }
        if (!signedBy(request, result.getSignerCertificates().getFirst().getEncoded())) {
            throw new SecurityException("the APK is signed with another key");
        }
        var info = PackageTools.INSTANCE.getPackageInfo(apk);
        var meta = info.applicationInfo.metaData;
        String library = meta.getString("tachiyomix.extensionLib");
        // apk-parser writes an Android TYPE_FLOAT as {4:bits}.
        if (library != null && library.startsWith("{4:") && library.endsWith("}")) {
            int bits = Integer.parseInt(library.substring(3, library.length() - 1));
            library = Float.toString(Float.intBitsToFloat(bits));
        }
        if (library == null && info.versionName != null && info.versionName.lastIndexOf('.') > 0) {
            library = info.versionName.substring(0, info.versionName.lastIndexOf('.'));
        }
        if (!request.getString("package").equals(info.packageName)
            || info.versionCode != request.getInt("version") || !LIBRARIES.contains(library)) {
            throw new SecurityException("the APK is not what the catalogue says: " + info.packageName + " "
                + info.versionCode + ", library " + library);
        }
        return Objects.requireNonNull(meta.getString("tachiyomi.extension.class"), "no entry point");
    }

    // Random access verifies the signatures even with META-INF at the end of the file.
    private static void jar(JSONObject request, Path file, String classes) throws Exception {
        try (JarFile jar = new JarFile(file.toFile(), true)) {
            var manifest = jar.getManifest();
            if (manifest == null || manifest.getMainAttributes().containsKey(Attributes.Name.CLASS_PATH)) {
                throw new SecurityException("unusable JAR manifest");
            }
            long left = UNPACKED;
            Set<String> names = new HashSet<>();
            for (var entry : Collections.list(jar.entries())) {
                String name = entry.getName();
                if (!names.add(name) || !plain(name)) {
                    throw new SecurityException("ambiguous path in the JAR");
                }
                if (entry.isDirectory() || SIGNATURE.contains(name)) {
                    continue;
                }
                if (entry.getSize() < 0 || (left -= entry.getSize()) < 0) {
                    throw new IOException("the JAR is too large");
                }
                try (var in = jar.getInputStream(entry)) {
                    in.transferTo(OutputStream.nullOutputStream());
                }
                var signers = entry.getCodeSigners();
                if (signers == null || signers.length != 1) {
                    throw new SecurityException("a file in the JAR has no single signature");
                }
                if (!signedBy(request, signers[0].getSignerCertPath().getCertificates().getFirst().getEncoded())) {
                    throw new SecurityException("the JAR is signed with another key");
                }
            }
            var factory = DocumentBuilderFactory.newInstance();
            factory.setFeature("http://apache.org/xml/features/disallow-doctype-decl", true);
            factory.setAttribute(XMLConstants.ACCESS_EXTERNAL_DTD, "");
            factory.setAttribute(XMLConstants.ACCESS_EXTERNAL_SCHEMA, "");
            var description = jar.getJarEntry("AndroidManifest.xml");
            if (description == null) {
                throw new SecurityException("the JAR does not describe its package");
            }
            try (var in = jar.getInputStream(description)) {
                var root = factory.newDocumentBuilder().parse(in).getDocumentElement();
                var data = root.getElementsByTagName("meta-data");
                boolean same = false;
                for (int i = 0; i < data.getLength(); i++) {
                    var node = (Element) data.item(i);
                    if ("tachiyomi.extension.class".equals(node.getAttribute("android:name"))) {
                        same = classes.equals(node.getAttribute("android:value"));
                    }
                }
                if (!same || !request.getString("package").equals(root.getAttribute("package"))
                    || !Integer.toString(request.getInt("version")).equals(root.getAttribute("android:versionCode"))) {
                    throw new SecurityException("the JAR and the APK describe different packages");
                }
            }
        }
    }

    private static boolean plain(String name) {
        return !name.startsWith("/") && !name.contains("\\") && !name.contains("../") && !name.contains(":");
    }

    /** Turn the Android code of a package whose signature holds into Java classes. */
    static void convert(Path apk, Path jar) throws Exception {
        Path raw = jar.resolveSibling("classes.jar");
        var handler = new BaksmaliBaseDexExceptionHandler();
        Dex2jar.from(MultiDexFileReader.open(Files.readAllBytes(apk))).withExceptionHandler(handler)
            .topoLogicalSort().skipDebug(true).dontSanitizeNames(true).computeFrames(true).to(raw);
        if (handler.hasException()) {
            throw new Failure("unsupported", "the Android code could not be converted");
        }
        BytecodeEditor.INSTANCE.fixAndroidClasses(raw);
        try (var out = new JarOutputStream(Files.newOutputStream(jar, StandardOpenOption.CREATE_NEW))) {
            long left = UNPACKED;
            for (Path file : List.of(raw, apk)) {
                try (var zip = new ZipFile(file.toFile())) {
                    for (var entry : Collections.list(zip.entries())) {
                        String name = entry.getName();
                        boolean code = name.endsWith(".dex") || name.endsWith(".class")
                            || name.toUpperCase(Locale.ROOT).startsWith("META-INF/");
                        if (entry.isDirectory() || file.equals(apk) && code) {
                            continue;
                        }
                        if (!plain(name) || entry.getSize() < 0 || (left -= entry.getSize()) < 0) {
                            throw new SecurityException("unusable file in the APK");
                        }
                        out.putNextEntry(new JarEntry(name));
                        try (var in = zip.getInputStream(entry)) {
                            in.transferTo(out);
                        }
                        out.closeEntry();
                    }
                }
            }
        }
        Files.delete(raw);
    }
}
