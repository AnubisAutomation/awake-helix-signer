import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.sivilization.anubisauto.accountwatch"
    compileSdk = 36

    defaultConfig {
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.9.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    // The periodic background check (15 minutes at least, network required).
    implementation("androidx.work:work-runtime:2.9.1")
    // The website's alerts pushed to this device (bots.app_push). Works only
    // when the build carries the Firebase settings (google-services values,
    // build/scripts/android.sh) and the device has Google Play services;
    // otherwise the app's own background check stays the only one.
    implementation("com.google.firebase:firebase-messaging:25.1.3")
    implementation(project(":tauri-android"))
}
