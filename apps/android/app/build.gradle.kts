plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val signing = listOf("ANDROID_KEYSTORE_FILE", "ANDROID_KEYSTORE_PASSWORD", "ANDROID_KEY_ALIAS", "ANDROID_KEY_PASSWORD")
    .associateWith { System.getenv(it).orEmpty() }
val hasReleaseSigning = signing.values.all { it.isNotBlank() }

android {
    namespace = "app.mattrax.android"
    compileSdk = 36
    ndkVersion = "27.2.12479018"
    defaultConfig {
        applicationId = "app.mattrax.android"
        minSdk = 30
        targetSdk = 36
        versionCode = (findProperty("mattraxVersionCode") as String?)?.toIntOrNull() ?: 1
        versionName = (findProperty("mattraxVersionName") as String?) ?: "0.0.0"
    }
    signingConfigs {
        if (hasReleaseSigning) create("release") {
            storeFile = file(signing.getValue("ANDROID_KEYSTORE_FILE"))
            storePassword = signing.getValue("ANDROID_KEYSTORE_PASSWORD")
            keyAlias = signing.getValue("ANDROID_KEY_ALIAS")
            keyPassword = signing.getValue("ANDROID_KEY_PASSWORD")
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // CI builds without signing secrets use debug signing so PR artifacts are installable.
            signingConfig = signingConfigs.getByName(if (hasReleaseSigning) "release" else "debug")
        }
    }
    buildFeatures { compose = true; buildConfig = false }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    packaging { resources { excludes += "/META-INF/{AL2.0,LGPL2.1}" } }
    testOptions { unitTests.isReturnDefaultValues = true }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2024.10.01"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.lifecycle:lifecycle-viewmodel-ktx:2.8.7")
    implementation("androidx.work:work-runtime-ktx:2.10.0")
    implementation("androidx.browser:browser:1.8.0")
    testImplementation("junit:junit:4.13.2")
}
