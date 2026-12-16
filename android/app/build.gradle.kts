plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
}

android {
    namespace = "com.hukiime.ime"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.hukiime.ime"
        minSdk = 26
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }

    kotlinOptions {
        jvmTarget = "11"
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }
}

dependencies {
    // JVM unit tests (src/test): JUnit 4 + a REAL org.json, because the unit-test
    // android.jar only carries stubs whose methods throw "Stub!".
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}

// ── Rust (NDK) build automation ─────────────────────────────────
// Builds the hukiime-android cdylib for each ABI with cargo-ndk and
// copies the resulting .so into jniLibs, so `./gradlew assembleDebug`
// always ships up-to-date Rust code.
val ndkAbis = listOf("arm64-v8a", "armeabi-v7a", "x86_64")
val rustSrcDir: File = File(rootDir.parentFile, "crates/hukiime-android")
val rustWorkspace: File = File(rootDir.parentFile, "crates") // ime-core & friends must count as inputs
val rustOutDir: File = File(rootDir.parentFile, "target")
val jniLibsDir: File = File(projectDir, "src/main/jniLibs")

fun rustTrt(abi: String): String = when (abi) {
    "arm64-v8a" -> "aarch64-linux-android"
    "armeabi-v7a" -> "armv7-linux-androideabi"
    "x86_64" -> "x86_64-linux-android"
    else -> error("unknown abi: $abi")
}

fun cargoNdkCmd(abi: String): List<String> = listOf(
    "cargo", "ndk", "-t", abi, "build", "--release", "-p", "hukiime-android",
)

fun rustSoPath(abi: String): File = File(rustOutDir, "${rustTrt(abi)}/release/libhukiime_android.so")

fun abiDest(abi: String): File = File(jniLibsDir, abi).resolve("libhukiime_android.so")

fun isUpToDate(abi: String): Boolean {
    val dest = abiDest(abi)
    if (!dest.exists()) return false
    if (!rustSoPath(abi).exists()) return false
    // any Rust source/manifest in the workspace newer than the installed .so
    val newest = rustWorkspace.walkBottomUp()
        .filter { it.isFile && it.extension in setOf("rs", "toml") }
        .maxBy { it.lastModified() }?.lastModified() ?: 0L
    return dest.lastModified() >= newest
}

val buildRustLibs = tasks.register("buildRustLibs") {
    group = "hukiime"
    description = "Build the Rust NDK library for all ABIs into jniLibs"
    doLast {
        for (abi in ndkAbis) {
            // cargo is the source of truth for up-to-dateness (gradle cannot
            // track the NDK sysroot or the crates.io registry); skip the
            // build when nothing changed so incremental builds stay fast.
            if (isUpToDate(abi)) {
                logger.lifecycle("$abi: up-to-date, skipping")
                continue
            }
            logger.lifecycle("$abi: building hukiime-android (cargo ndk)")
            exec {
                commandLine(cargoNdkCmd(abi))
                workingDir = rustSrcDir
            }
            val src = rustSoPath(abi)
            require(src.exists()) { "cargo ndk finished but $src is missing" }
            abiDest(abi).parentFile.mkdirs()
            src.copyTo(abiDest(abi), overwrite = true)
            logger.lifecycle("$abi: installed ${abiDest(abi).length()} bytes")
        }
    }
}

tasks.named("preBuild") {
    dependsOn(buildRustLibs)
}
