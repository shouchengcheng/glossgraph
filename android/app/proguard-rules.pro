# GlossGraph Android R8 / ProGuard Rules

# Keep Kotlinx Serialization generated serializers & @Serializable domain models
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt

-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class com.glossgraph.android.core.**$$serializer { *; }
-keepclassmembers class com.glossgraph.android.core.** {
    *** Companion;
}
-keepclasseswithmembers class com.glossgraph.android.core.** {
    kotlinx.serialization.KSerializer serializer(...);
}

# Keep Room database, entities, and DAOs
-keep class * extends androidx.room.RoomDatabase
-keep @androidx.room.Entity class *
-dontwarn androidx.room.paging.**

# Keep Kotlin Coroutines metadata needed by Dispatchers.Main
-keepnames class kotlinx.coroutines.internal.MainDispatcherFactory {}
-keepnames class kotlinx.coroutines.CoroutineExceptionHandler {}
-keepclassmembers class kotlinx.coroutines.** {
    volatile <fields>;
}
