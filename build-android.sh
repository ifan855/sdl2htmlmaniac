#!/bin/bash
# Build script for sdl2htmlmaniac Android APK
# Usage: ./build-android.sh

set -e

echo "Building sdl2htmlmaniac for Android..."

# Check prerequisites
command -v cargo-ndk &> /dev/null || {
    echo "Error: cargo-ndk not installed. Run: cargo install cargo-ndk"
    exit 1
}

command -v gradle &> /dev/null || {
    echo "Error: gradle not installed"
    exit 1
}

# Build Rust for Android (ARM64, ARMv7, x86, x86_64)
echo "Building Rust native library for Android..."
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86 -t x86_64 -p 21 build --release

# Copy native libs to Android project
 echo "Copying native libraries..."
mkdir -p android/app/src/main/jniLibs/{arm64-v8a,armeabi-v7a,x86,x86_64}
cp target/aarch64-linux-android/release/libsdl2htmlmaniac.so android/app/src/main/jniLibs/arm64-v8a/
cp target/armv7-linux-androideabi/release/libsdl2htmlmaniac.so android/app/src/main/jniLibs/armeabi-v7a/
cp target/i686-linux-android/release/libsdl2htmlmaniac.so android/app/src/main/jniLibs/x86/
cp target/x86_64-linux-android/release/libsdl2htmlmaniac.so android/app/src/main/jniLibs/x86_64/

# Build APK with Gradle
echo "Building APK with Gradle..."
cd android
gradle assembleDebug

echo ""
echo "Build complete!"
echo "APK location: android/app/build/outputs/apk/debug/app-debug.apk"
