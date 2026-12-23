import java.io.ByteArrayOutputStream

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// The app's version is the last commit to this folder, the way the other devices' is the last commit to their code: the
// app compares it with the `android-version` file GitHub's build publishes and offers the newer build when they differ.
val hiveVersion: String = (findProperty("hiveVersion") as String?) ?: runCatching {
    val out = ByteArrayOutputStream()
    exec { commandLine("git", "log", "-1", "--format=%h", "--abbrev=12", "--", rootDir.path); standardOutput = out; isIgnoreExitValue = true }
    out.toString().trim()
}.getOrDefault("").ifEmpty { "dev" }

val hiveBuild: Int = ((findProperty("hiveBuild") as String?)?.toIntOrNull() ?: 1).coerceAtLeast(1)
val hiveVersionName: String = (findProperty("hiveVersionName") as String?)?.takeIf { it.isNotBlank() } ?: "1.0.$hiveBuild"
val hiveUnsigned: Boolean = (findProperty("hiveUnsigned") as String?)?.equals("true", ignoreCase = true) == true

android {
    namespace = "app.hive.android"
    compileSdk = 35
    defaultConfig {
        applicationId = "app.hive.android"
        // Android 11: an accessibility service can take screenshots (takeScreenshot) and press Enter in a field.
        minSdk = 30
        targetSdk = 35
        versionCode = hiveBuild
        versionName = hiveVersionName
        buildConfigField("String", "HIVE_VERSION", "\"$hiveVersion\"")
    }
    flavorDimensions += "distribution"
    productFlavors {
        // GitHub Releases / direct sideload APK: includes in-app update checks against GitHub Releases.
        create("direct") {
            dimension = "distribution"
            buildConfigField("boolean", "SELF_UPDATE", "true")
        }
        // Google Play Store AAB (bundleStoreRelease) and F-Droid APK (assembleStoreRelease):
        // strips REQUEST_INSTALL_PACKAGES and disables GitHub self-updating so store updates stay compliant.
        create("store") {
            dimension = "distribution"
            buildConfigField("boolean", "SELF_UPDATE", "false")
        }
    }
    // Strip proprietary Google dependency metadata block for clean F-Droid reproducible builds.
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }
    bundle {
        abi { enableSplit = true }
        density { enableSplit = true }
        language { enableSplit = true }
    }
    // GitHub's build signs with the release keystore (android.yml), so every published build installs over the last one.
    // Separate Play Store upload key supported via HIVE_ANDROID_PLAY_KEYSTORE (falls back to HIVE_ANDROID_KEYSTORE).
    signingConfigs {
        create("club") {
            storeFile = (System.getenv("HIVE_ANDROID_KEYSTORE") ?: "").takeIf { it.isNotEmpty() }?.let { file(it) }
            storePassword = System.getenv("HIVE_ANDROID_KEY_PASSWORD")
            keyAlias = System.getenv("HIVE_ANDROID_KEY_ALIAS") ?: "hive"
            keyPassword = System.getenv("HIVE_ANDROID_KEY_PASSWORD")
        }
        create("play") {
            val ks = (System.getenv("HIVE_ANDROID_PLAY_KEYSTORE") ?: System.getenv("HIVE_ANDROID_KEYSTORE") ?: "")
            val pw = System.getenv("HIVE_ANDROID_PLAY_KEY_PASSWORD") ?: System.getenv("HIVE_ANDROID_KEY_PASSWORD")
            storeFile = ks.takeIf { it.isNotEmpty() }?.let { file(it) }
            storePassword = pw
            keyAlias = System.getenv("HIVE_ANDROID_PLAY_KEY_ALIAS") ?: System.getenv("HIVE_ANDROID_KEY_ALIAS") ?: "hive"
            keyPassword = pw
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = when {
                hiveUnsigned -> null
                !System.getenv("HIVE_ANDROID_PLAY_KEYSTORE").isNullOrEmpty() -> signingConfigs.getByName("play")
                !System.getenv("HIVE_ANDROID_KEYSTORE").isNullOrEmpty() -> signingConfigs.getByName("club")
                else -> signingConfigs.getByName("debug")
            }
        }
    }
    buildFeatures { buildConfig = true }
    compileOptions { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
    kotlinOptions { jvmTarget = "17" }
    // org.json in local unit tests: the real one, not the SDK's stubs that throw.
    testOptions { unitTests.isReturnDefaultValues = true }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
