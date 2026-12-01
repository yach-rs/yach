plugins {
    id("com.android.application")
}

// From the repository root, run direnv exec . make build_mobile_android.
// Gradle packages the resulting ABI-specific libposeidon.so files from that directory.
android {
    namespace = "me.yach.mobile"
    compileSdk = 35

    defaultConfig {
        applicationId = "me.yach.mobile"
        minSdk = 21
        targetSdk = 35
    }
}

dependencies {
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
}
