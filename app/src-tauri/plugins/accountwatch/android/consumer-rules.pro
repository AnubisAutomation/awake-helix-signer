# The plugin class and its argument classes are found by reflection (Tauri
# commands, Jackson); WorkManager creates the worker by its class name.
-keep class com.sivilization.anubisauto.accountwatch.** { *; }

# WorkManager starts with the app (androidx.startup) and creates these by
# reflection. R8's full mode drops constructors only reached that way, and
# WorkManager 2.9's own rules keep the classes but not their constructors:
# 0.7.2 and 0.7.3 closed at once on every Android phone with
# "Failed to create an instance of class androidx.work.impl.WorkDatabase"
# (Room instantiates WorkDatabase_Impl with its no-argument constructor).
-keep class * extends androidx.room.RoomDatabase { <init>(); }
-keep class * extends androidx.work.InputMerger { <init>(); }
-keep class * extends androidx.work.ListenableWorker { public <init>(android.content.Context, androidx.work.WorkerParameters); }
