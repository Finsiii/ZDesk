# The runtime looks up the Rust JNI exports by their Java class and method names.
-keep,allowshrinking class com.zerobits.zdesk.NativeCore {
    native <methods>;
}
