plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

val cargoPackage = providers.fileContents(rootProject.layout.projectDirectory.file("../Cargo.toml"))
    .asText.get().substringAfter("[package]", "").substringBefore("\n[")
val releaseVersion = Regex("""(?m)^version[ \t]*=[ \t]*"(([0-9]{1,4})\.([0-9]{1,3})\.([0-9]{1,3}))"[ \t]*(?:#.*)?$""")
    .find(cargoPackage) ?: error("Cargo.toml [package].version must be a release version (major.minor.patch), with minor and patch below 1000")
val (ssalVersion, major, minor, patch) = releaseVersion.destructured
val ssalVersionCode = 1 + major.toLong() * 1_000_000 + minor.toInt() * 1_000 + patch.toInt()
require(ssalVersionCode <= 2_100_000_000) { "Cargo.toml version exceeds the Android versionCode limit" }

android {
    namespace = "alyac.android.ssalsurface"
    compileSdk {
        version = release(37)
    }

    defaultConfig {
        applicationId = "alyac.android.ssalsurface"
        minSdk = 33
        targetSdk = 37
        versionCode = ssalVersionCode.toInt()
        versionName = ssalVersion

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.22.1"
        }
    }

    buildTypes {
        release {
            optimization {
                enable = true
                packageScope = setOf("androidx.**", "kotlin.**", "kotlinx.**")
            }
        }
    }
    buildFeatures {
        compose = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }
}

dependencies {
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.activity.ktx)
    implementation(libs.androidx.appcompat)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.constraintlayout)
    implementation(libs.androidx.core.ktx)
    implementation(libs.material)
    implementation(libs.miuix.android)
    implementation(libs.androidx.navigationevent.compose)
    implementation(libs.icons.lucide)
    testImplementation(libs.junit)
    androidTestImplementation(libs.androidx.espresso.core)
    androidTestImplementation(libs.androidx.junit)
}
