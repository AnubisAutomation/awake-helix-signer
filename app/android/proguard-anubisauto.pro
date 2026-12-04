# R8 keep rules for the release APK, copied into the generated project
# (src-tauri/gen/android/app, not in git) by build/scripts/android.sh; its
# release build reads every app/**/*.pro there.

# ML Kit (QR scanning, tauri-plugin-barcode-scanner) builds its parts by
# reflection. R8's full mode (the Android Gradle plugin's default) stripped
# what it needs: the first camera frame crashed the app with a
# NullPointerException in mlkit_vision_common (InputImage.fromMediaImage),
# seen 2026-12-04 in 0.7.4 and 0.8.0 on Android 14 and 16.
-keep class com.google.mlkit.** { *; }
-keep class com.google.android.gms.internal.mlkit_common.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_common.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_barcode.** { *; }
