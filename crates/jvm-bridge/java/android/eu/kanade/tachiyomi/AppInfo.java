package eu.kanade.tachiyomi;

import java.util.Arrays;
import java.util.List;

/** Stands in for the class of the same name in compat.jar, which asks its server. */
public final class AppInfo {
    public static final AppInfo INSTANCE = new AppInfo();

    private AppInfo() {}

    public int getVersionCode() {
        return 1;
    }

    public String getVersionName() {
        return "1.0";
    }

    public List<String> getSupportedImageMimeTypes() {
        return Arrays.asList("image/jpeg", "image/png", "image/gif", "image/webp", "image/avif", "image/heif", "image/jxl");
    }
}
