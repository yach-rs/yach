plugins {
    id("com.android.application")
}

val releaseVersionCode = providers.gradleProperty("yachVersionCode")
val releaseVersionName = providers.gradleProperty("yachVersionName")

android {
    namespace = "me.yach.mobile"
    compileSdk = 37

    defaultConfig {
        applicationId = "me.yach.mobile"
        minSdk = 21
        targetSdk = 37
        releaseVersionCode.orNull?.let {
            val code = it.toIntOrNull()
            require(code != null && code in 1..2_100_000_000) { "Invalid Play version code: $it" }
            versionCode = code
        }
        releaseVersionName.orNull?.let { versionName = it }
        manifestPlaceholders["appLabel"] = "Yach"
    }

    buildTypes {
        // A separate app ID lets the sideloaded debug APK sit beside the Play install.
        getByName("debug") {
            applicationIdSuffix = ".debug"
            manifestPlaceholders["appLabel"] = "Yach Debug"
        }
    }
}

dependencies {
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")

    constraints {
        implementation("androidx.fragment:fragment:1.8.9")
    }
}
