import java.nio.file.Files
import java.nio.file.StandardCopyOption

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

abstract class StageSsalModule : DefaultTask() {
    @get:InputFiles
    @get:SkipWhenEmpty
    @get:PathSensitive(PathSensitivity.NAME_ONLY)
    abstract val moduleZip: RegularFileProperty

    @get:OutputDirectory
    abstract val assetsDirectory: DirectoryProperty

    @TaskAction
    fun stage() {
        val zip = moduleZip.get().asFile.toPath()
        val assets = Files.createDirectories(assetsDirectory.get().asFile.toPath())
        Files.copy(zip, assets.resolve(zip.fileName), StandardCopyOption.REPLACE_EXISTING)
    }
}

androidComponents.onVariants { variant ->
    val stageModule = tasks.register<StageSsalModule>("stage${variant.name.replaceFirstChar { it.uppercaseChar() }}SsalModule") {
        moduleZip.set(rootProject.layout.projectDirectory.file("../out/ssal-module.zip"))
    }
    variant.sources.assets?.addGeneratedSourceDirectory(stageModule, StageSsalModule::assetsDirectory)
}

android {
    namespace = "alyac.android.ssalsurface"
    compileSdk {
        version = release(37)
    }
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "alyac.android.ssal"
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

apply(from = rootProject.file("ci-signing.gradle"))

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
