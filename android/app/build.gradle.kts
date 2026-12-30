plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.mewser.android"
    compileSdk = 34

    defaultConfig {
        applicationId = "org.mewser.android"
        minSdk = 24
        targetSdk = 34
        versionCode = 4
        versionName = "0.3.1"

        ndk {
            abiFilters += "arm64-v8a"
        }
    }

    val releaseKeystorePath = System.getenv("MEWSER_KEYSTORE_PATH")?.trim().orEmpty()
    val hasReleaseKeystore = releaseKeystorePath.isNotEmpty() && file(releaseKeystorePath).exists()

    signingConfigs {
        if (hasReleaseKeystore) {
            create("release") {
                storeFile = file(releaseKeystorePath)
                storePassword = System.getenv("MEWSER_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("MEWSER_KEY_ALIAS")
                keyPassword = System.getenv("MEWSER_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (hasReleaseKeystore) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.browser:browser:1.8.0")
}
