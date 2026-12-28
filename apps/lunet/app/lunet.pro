# Preserve readable crash reports for early releases.
-dontobfuscate

# Rust calls these two constructors by class name and JVM signature.
-keep,allowoptimization class com.langame.lunet.CompressedFrame { <init>(...); }
-keep,allowoptimization class com.langame.lunet.CompressedAudioFrame { <init>(...); }

# JNI entry points must match the symbols exported by the native libraries.
-keepclasseswithmembers,includedescriptorclasses,allowoptimization class com.langame.lunet.** {
    native <methods>;
}
