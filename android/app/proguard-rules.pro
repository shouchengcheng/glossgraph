# GlossGraph Android R8 / ProGuard Rules (AGP 8.7 R8 Full Mode compatible)

# Preserve generic signatures, enclosing methods, inner classes, and runtime annotations
# required by kotlinx.serialization polymorphic sealed classes and Room metadata.
-keepattributes Signature, InnerClasses, EnclosingMethod, *Annotation*, RuntimeVisibleAnnotations, AnnotationDefault

# Keep all domain models (Document / Card / Anchor / AnchorPayload / AnnotationColor / MindMapNode),
# sealed subclasses, enum names, Companion objects, and generated $$serializer classes.
-dontnote kotlinx.serialization.AnnotationsKt
-keep,includedescriptorclasses class com.glossgraph.android.core.** { *; }
-keep,includedescriptorclasses class com.glossgraph.android.core.**$$serializer { *; }
-keepclassmembers enum com.glossgraph.android.core.** {
    public static **[] values();
    public static ** valueOf(java.lang.String);
}
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class kotlinx.serialization.internal.** { *; }

# Keep Room database, generated *_Impl classes, @Entity models, @Dao interfaces, and Vault data layer
-keep class * extends androidx.room.RoomDatabase { *; }
-keep @androidx.room.Entity class * { *; }
-keep @androidx.room.Dao interface * { *; }
-keep class com.glossgraph.android.data.** { *; }
-dontwarn androidx.room.paging.**

# Keep PDF rendering pipeline, SAF local import helpers, viewport rules, and AndroidViewModel reflection ctor
-keep class com.glossgraph.android.doc.** { *; }
-keep class com.glossgraph.android.ui.document.** { *; }
-keep class com.glossgraph.android.GlossViewModel {
    public <init>(android.app.Application);
}
-keep class com.glossgraph.android.DocumentPageRenderState { *; }
-keep class com.glossgraph.android.DocumentPageRenderState$* { *; }

# Keep JNI / UniFFI / JNA bridge classes and native methods (defensive guard for native extensions)
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class uniffi.** { *; }
-dontwarn com.sun.jna.**
-dontwarn uniffi.**

# Keep Kotlin Coroutines metadata needed by Dispatchers.Main
-keepnames class kotlinx.coroutines.internal.MainDispatcherFactory {}
-keepnames class kotlinx.coroutines.CoroutineExceptionHandler {}
-keepclassmembers class kotlinx.coroutines.** {
    volatile <fields>;
}
