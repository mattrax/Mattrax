# Keep the JNI bridge and device admin receiver names stable for Rust.
-keep class app.mattrax.mdm.Engine { *; }
-keep class app.mattrax.mdm.PlatformBridge { *; }
-keep class app.mattrax.mdm.MdmDeviceAdminReceiver { *; }
