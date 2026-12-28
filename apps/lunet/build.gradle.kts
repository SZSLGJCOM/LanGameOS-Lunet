plugins { id("com.android.application") version "9.4.1" apply false }

// A desktop snapshot keeps rebuildable Gradle output in the host's fixed cache.
providers.gradleProperty("lunetBuildRoot").orNull?.let { outputRoot ->
    allprojects {
        layout.buildDirectory.set(file(outputRoot).resolve(if (path == ":") "root" else path.substring(1).replace(':', '/')))
    }
}
