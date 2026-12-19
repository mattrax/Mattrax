# Keep the JNI bridge and device admin receiver names stable for Rust.
-keep class app.mattrax.android.Engine { *; }
-keep class app.mattrax.android.PlatformBridge { *; }
-keep class app.mattrax.android.MdmDeviceAdminReceiver { *; }
