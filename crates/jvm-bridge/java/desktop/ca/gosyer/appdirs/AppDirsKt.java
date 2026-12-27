package ca.gosyer.appdirs;

import kotlin.Unit;
import kotlin.jvm.functions.Function1;

/**
 * Stands in front of the class of the same name in compat.jar, which loads JNA to ask
 * Windows for folders. AndroidCompat asks for them at every start and then uses the
 * folder it was given instead.
 */
public final class AppDirsKt {
    private AppDirsKt() {}

    public static AppDirs AppDirs(Function1<? super AppDirsConfig, Unit> configure) {
        return new Home(System.getProperty("user.home"));
    }

    private record Home(String folder) implements AppDirs {
        @Override
        public String getUserDataDir(boolean roaming) {
            return folder;
        }

        @Override
        public String getUserConfigDir(boolean roaming) {
            return folder;
        }

        @Override
        public String getUserCacheDir() {
            return folder;
        }

        @Override
        public String getSiteDataDir(boolean multiPath) {
            return folder;
        }

        @Override
        public String getSiteConfigDir(boolean multiPath) {
            return folder;
        }

        @Override
        public String getUserLogDir() {
            return folder;
        }

        @Override
        public String getSharedDir() {
            return folder;
        }
    }
}
