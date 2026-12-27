package org.rustls.platformverifier

/** Gradle writes this for the published library; Rune's packager does not run Gradle. */
internal object BuildConfig {
    const val TEST: Boolean = false
}
