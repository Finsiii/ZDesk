plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val includeTsnet = providers.gradleProperty("zdeskWithTsnet").map { it == "true" }.orElse(false)
val supportedAbis = setOf("x86_64", "arm64-v8a")
val targetAbi = providers.gradleProperty("zdeskAbi").orNull
require(targetAbi == null || targetAbi in supportedAbis) { "Invalid ZDesk Android ABI: $targetAbi" }

android {
    namespace = "com.zerobits.zdesk"
    compileSdk = 36
    ndkVersion = "27.0.12077973"

    defaultConfig {
        applicationId = "com.zerobits.zdesk"
        minSdk = 26
        targetSdk = 36
        versionCode = 5
        versionName = "0.1.4"
        ndk.abiFilters += targetAbi?.let(::setOf) ?: supportedAbis
        buildConfigField("boolean", "ZDESK_TSNET_INCLUDED", includeTsnet.get().toString())
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets.getByName("debug").jniLibs.srcDir(layout.buildDirectory.dir("rust/debug/jniLibs"))
    sourceSets.getByName("release").jniLibs.srcDir(layout.buildDirectory.dir("rust/release/jniLibs"))
    sourceSets.getByName("main").res.srcDir(rootProject.file("../../assets/brand"))
    sourceSets.getByName("main").assets.srcDir(layout.buildDirectory.dir("notices/assets"))
    if (includeTsnet.get()) {
        sourceSets.getByName("main").jniLibs.srcDir(layout.buildDirectory.dir("tsnet/jniLibs"))
    }
}

kotlin { jvmToolchain(17) }

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.11.01"))
    implementation("androidx.activity:activity-compose:1.11.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.foundation:foundation")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
}
