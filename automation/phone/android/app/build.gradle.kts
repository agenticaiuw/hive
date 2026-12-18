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

android {
    namespace = "app.hive.android"
    compileSdk = 35
    defaultConfig {
        applicationId = "app.hive.android"
        // Android 11: an accessibility service can take screenshots (takeScreenshot) and press Enter in a field.
        minSdk = 30
        targetSdk = 35
        versionCode = ((findProperty("hiveBuild") as String?)?.toIntOrNull() ?: 1)
        versionName = hiveVersion
        buildConfigField("String", "HIVE_VERSION", "\"$hiveVersion\"")
    }
    // GitHub's build signs with the club's key (android.yml), so every published build installs over the last one.
    signingConfigs {
        create("club") {
            storeFile = (System.getenv("HIVE_ANDROID_KEYSTORE") ?: "").takeIf { it.isNotEmpty() }?.let { file(it) }
            storePassword = System.getenv("HIVE_ANDROID_KEY_PASSWORD")
            keyAlias = System.getenv("HIVE_ANDROID_KEY_ALIAS") ?: "hive"
            keyPassword = System.getenv("HIVE_ANDROID_KEY_PASSWORD")
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = if (System.getenv("HIVE_ANDROID_KEYSTORE").isNullOrEmpty()) signingConfigs.getByName("debug") else signingConfigs.getByName("club")
        }
    }
    buildFeatures { buildConfig = true }
    compileOptions { sourceCompatibility = JavaVersion.VERSION_17; targetCompatibility = JavaVersion.VERSION_17 }
    kotlinOptions { jvmTarget = "17" }
    // org.json in local unit tests: the real one, not the SDK's stubs that throw.
    testOptions { unitTests.isReturnDefaultValues = true }
}

dependencies {
    implementation("computer.iroh:iroh-android:1.2.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.9.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
