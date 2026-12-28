import java.security.MessageDigest

import java.nio.file.Files

plugins { id("com.android.application") }

dependencies {
    // Pairing QR decoding only (Apache-2.0, pure Java, no transitive dependencies); camera uses Camera2.
    implementation("com.google.zxing:core:3.5.4")
    testImplementation("junit:junit:4.13.2")
}

val lunetAbis = providers.gradleProperty("lunetAbi").orElse("arm64-v8a").get().split(',')
require(lunetAbis.isNotEmpty() && lunetAbis.size == lunetAbis.distinct().size &&
    lunetAbis.all { it in setOf("arm64-v8a", "x86_64") }) { "Unsupported or duplicate Lunet ABI: $lunetAbis" }
val lunetNativeRoot = providers.gradleProperty("lunetNativeRoot").orNull?.let { file(it) }
    ?: layout.projectDirectory.dir("src/main/jniLibs").asFile
// Debug-only native root: build.ps1 places source-built debug ELFs (libwl_smoke.so) here. It is
// appended to the debug source set only, so release never sees it.
val lunetDebugNativeRoot = providers.gradleProperty("lunetDebugNativeRoot").orNull?.let { file(it) }
val lunetDebugKeystore = providers.gradleProperty("lunetDebugKeystore").orNull?.let { file(it) }
// An offline build of the optional Mali counter adapter supplies two isolated source sets.
// Never include its CMake tree, a different ABI or an unrelated asset from the caller's root.
val lunetArmCountersRoot = providers.gradleProperty("lunetArmCountersRoot")
    .orElse(providers.environmentVariable("LUNET_ARM_COUNTERS_ROOT")).orNull
    ?.takeIf { it.isNotBlank() && "arm64-v8a" in lunetAbis }?.let { path ->
        val root = file(path)
        val library = root.resolve("jniLibs/arm64-v8a/liblunet_arm_counters.so")
        val license = root.resolve("assets/licenses/arm-libGPUCounters-2.5.0-LICENSE.md")
        for (entry in listOf(library, license)) {
            val directory = entry.parentFile
            require(directory.parentFile.listFiles()?.singleOrNull() == directory &&
                directory.listFiles()?.singleOrNull() == entry && entry.isFile && entry.length() > 0) {
                "Expected only ${entry.name} under ${directory.parentFile}. Run tools/arm-counters/build.ps1."
            }
        }
        val licenseHash = MessageDigest.getInstance("SHA-256").digest(license.readBytes())
            .joinToString("") { "%02x".format(it) }
        require(licenseHash == "e5e2f280c52c6ed2ce95bb5e33bc8e089e7d21bb7a0fa45b06201433ad48c3a0") {
            "The Arm libGPUCounters 2.5.0 MIT license does not match the upstream file."
        }
        root
    }
// Optional product provisioning. Never package a signing directory or an unreviewed tree.
val lunetSetupAssets = providers.gradleProperty("lunetSetupAssets")
    .orElse(providers.environmentVariable("LUNET_SETUP_ASSETS")).orNull?.let { path ->
        val root = file(path)
        val setup = root.resolve("lunet-setup")
        val files = setup.listFiles()?.toList().orEmpty()
        val names = files.map { it.name }.toSet()
        require(root.listFiles()?.singleOrNull() == setup && files.all { it.isFile && it.length() > 0 } &&
            names.size == 2 && "trusted_keys.json" in names &&
            ("default-setup.json" in names || "remote-catalog.json" in names)) {
            "lunetSetupAssets must contain only lunet-setup/trusted_keys.json and one signed setup or remote-catalog.json."
        }
        require(files.all { it.length() <= (if (it.name == "remote-catalog.json") 65_536L else 1_048_576L) }) {
            "Product configuration exceeds the setup or descriptor size limit."
        }
        val keys = setup.resolve("trusted_keys.json").readText().trim()
        val key = Regex("\"[a-f0-9]{64}\"")
        require(keys.startsWith('[') && keys.endsWith(']') &&
            keys.removeSurrounding("[", "]").split(',').all { key.matches(it.trim()) }) {
            "trusted_keys.json must be a non-empty JSON array of lowercase Ed25519 public keys."
        }
        root
    }

// The release signing key stays outside the build. Only its public configuration is an asset.
val lunetUpdateAssets = providers.gradleProperty("lunetUpdateAssets")
    .orElse(providers.environmentVariable("LUNET_UPDATE_ASSETS")).orNull?.let { path ->
        val root = file(path)
        val folder = root.resolve("lunet-update")
        val config = folder.resolve("config.json")
        require(root.listFiles()?.singleOrNull() == folder && folder.listFiles()?.singleOrNull() == config &&
            !Files.isSymbolicLink(folder.toPath()) && !Files.isSymbolicLink(config.toPath()) &&
            config.isFile && config.length() in 1..65_536L) {
            "lunetUpdateAssets must contain only lunet-update/config.json from update_release.py."
        }
        root
    }

// Offline kits are local, signed test inputs. They must not affect product trust or release APKs.
val lunetOfflineAssets = providers.gradleProperty("lunetOfflineAssets").orNull?.let { path ->
    require(lunetSetupAssets == null && lunetAbis == listOf("arm64-v8a")) {
        "An offline test kit requires a separate arm64-v8a build without product provisioning."
    }
    val root = file(path)
    val setup = root.resolve("lunet-setup")
    val payload = root.resolve("lunet-offline")
    val key = payload.resolve("public-key.hex")
    val previous = payload.resolve("previous-setup.sha256")
    val ancestors = payload.resolve("ancestor-setups.sha256")
    val entries = payload.listFiles()?.toList().orEmpty()
    val descriptor = setup.resolve("default-setup.json")
    require(listOf(root, setup, payload, descriptor).none { Files.isSymbolicLink(it.toPath()) } &&
        root.listFiles()?.toSet() == setOf(setup, payload) && setup.listFiles()?.singleOrNull() == descriptor &&
        descriptor.isFile && descriptor.length() in 1..1_048_576L && entries.size > 1 && key in entries &&
        entries.all { it.isFile && !Files.isSymbolicLink(it.toPath()) &&
            (it == key || (it == previous && it.length() == 64L && it.readText().matches(Regex("[a-f0-9]{64}"))) ||
                (it == ancestors && previous in entries && it.length() in 64L..1039L &&
                    it.readText().matches(Regex("[a-f0-9]{64}(\n[a-f0-9]{64}){0,15}"))) ||
                (it.name.matches(Regex("[a-f0-9]{64}[.]bin")) && it.length() > 0)) } &&
        entries.any { it.name.endsWith(".bin") } &&
        key.length() == 64L && key.readText().matches(Regex("[a-f0-9]{64}"))) {
        "Expected only the signed setup, public key and digest-addressed payloads from offline_apk.py."
    }
    root
}

// Keep the AssetManager path stable without maintaining two copies of each notice.
val licenseAssets = layout.buildDirectory.dir("generated/lunetLicenseAssets")
val prepareLicenseAssets = tasks.register<Sync>("prepareLicenseAssets") {
    from("../licenses") { into("licenses") }
    from(files("../../../LICENSE", "../../../NOTICE")) { into("licenses") }
    into(licenseAssets)
}

android {
    namespace = "com.langame.lunet"
    compileSdk = 37
    buildToolsVersion = "37.0.0"
    ndkVersion = "30.0.16248370"
    // Switching languages must also work offline when installed from an app bundle.
    bundle {
        language { enableSplit = false }
    }
    defaultConfig {
        applicationId = "com.langame.lunet"
        minSdk = 29 // Reliable hardware/software codec identity is available from API 29.
        targetSdk = 37
        versionCode = providers.gradleProperty("lunetVersionCode").orElse("13").get().toInt()
            .also { require(it in 1..2_100_000_000) }
        versionName = providers.gradleProperty("lunetVersionName").orElse("0.0.3").get()
            .also { require(it.isNotBlank() && it.toByteArray().size <= 128 && it.none(Char::isISOControl)) }
        testInstrumentationRunner = "com.langame.lunet.ProbeInstrumentation"
        manifestPlaceholders["exportLinuxSession"] = "false"
        ndk { abiFilters += lunetAbis }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildTypes {
        // Device tests start the session directly with adb. Players use the app or a shortcut.
        debug { manifestPlaceholders["exportLinuxSession"] = "true" }
        release {
            isDebuggable = false
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "lunet.pro")
        }
    }
    // A temporary Android cache must not silently create a different debug identity.
    lunetDebugKeystore?.let { signingConfigs.getByName("debug").storeFile = it }
    packaging {
        jniLibs {
            useLegacyPackaging = true // extractNativeLibs=true: Wine ELFs land executable in nativeLibraryDir.
            keepDebugSymbols.add("**/*.so") // Keep the exact bytes staged and hashed by build.ps1.
        }
    }
    androidResources {
        noCompress.addAll(listOf("tar", "zst"))
        if (lunetOfflineAssets != null) noCompress.add("bin")
    }
    sourceSets.getByName("main").apply {
        assets.directories += licenseAssets.get().asFile.absolutePath
        providers.gradleProperty("lunetGuestAssets").orNull?.let { assets.directories += it }
        lunetSetupAssets?.let { assets.directories += it.absolutePath }
        lunetUpdateAssets?.let { assets.directories += it.absolutePath }
        lunetArmCountersRoot?.let { assets.directories += it.resolve("assets").absolutePath }
        jniLibs.directories.apply {
            clear()
            add(lunetNativeRoot.path)
            lunetArmCountersRoot?.let { add(it.resolve("jniLibs").absolutePath) }
        }
    }
    // The debug source set already includes src/debug/jniLibs.
    lunetDebugNativeRoot?.let { sourceSets.getByName("debug").jniLibs.directories += it.path }
    lunetOfflineAssets?.let { sourceSets.getByName("debug").assets.directories += it.absolutePath }
}

tasks.register("verifyNativeLibrary") {
    doLast {
        val libraryRoot = lunetNativeRoot
        for (abi in lunetAbis) {
            check(!libraryRoot.resolve("$abi/liblunet_arm_counters.so").exists()) {
                "Supply liblunet_arm_counters.so and its license together using lunetArmCountersRoot."
            }
            check(libraryRoot.resolve("$abi/liblunet_core.so").isFile) {
                "Build lunet-core with --features android-jni for $abi before packaging."
            }
            if (abi == "arm64-v8a") {
                val icd = libraryRoot.resolve("$abi/liblunet_panvk_android.so")
                if (icd.isFile) {
                    check(icd.length() == 35_676_632L) {
                        "Packaged Verified Android ICD size ${icd.length()} does not match the pinned 35676632 bytes."
                    }
                    val digest = MessageDigest.getInstance("SHA-256").digest(icd.readBytes())
                        .joinToString("") { "%02x".format(it) }
                    check(digest == "df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0d") {
                        "Packaged Android ICD does not match the verified SHA-256 pin."
                    }
                } else {
                    logger.lifecycle("Verified Mali Android ICD is unavailable; no audited binary supplied.")
                }
            }
        }
    }
}
tasks.named("preBuild").configure { dependsOn(prepareLicenseAssets) }
// Host JVM tests do not load JNI. Verify each APK's input before its native merge.
tasks.matching { it.name.startsWith("merge") && it.name.endsWith("NativeLibs") }.configureEach {
    dependsOn("verifyNativeLibrary")
}
// Release guard: no debug/probe ELF may reach a release APK. Combined list + rule: every .so found
// in the debug jniLibs roots (src/debug/jniLibs, lunetDebugNativeRoot) except the guest runtime that
// main legitimately ships, plus any name matching the probe/smoke/hello/launcher rule.
val lunetReleaseGuestRuntime = setOf(
    "libproot.so",
    "libproot-loader.so",
    "libxkbcommon.so",
    "liblunet-gpu-probe.so",
)
val lunetDebugOnlyRule = Regex("""^lib(?:.*(?:probe|smoke|hello).*|lunet_launcher)\.so$""")
val lunetDebugOnlyNames = listOfNotNull(file("src/debug/jniLibs"), lunetDebugNativeRoot)
    .flatMap { root -> root.walkTopDown().filter { it.isFile && it.name.endsWith(".so") }.map { it.name }.toList() }
    .toSet() - lunetReleaseGuestRuntime
tasks.matching { it.name == "mergeReleaseNativeLibs" }.configureEach {
    val debugOnly = lunetDebugOnlyNames
    val rule = lunetDebugOnlyRule
    val releaseAllowed = lunetReleaseGuestRuntime
    doLast {
        val leaked = outputs.files.asFileTree.files.map { it.name }
            .filter { it !in releaseAllowed && (it in debugOnly || rule.matches(it)) }.distinct().sorted()
        check(leaked.isEmpty()) { "Release APK must not contain debug/probe native libraries: $leaked" }
    }
}

