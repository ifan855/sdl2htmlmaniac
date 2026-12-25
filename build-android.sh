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
export CMAKE_POLICY_VERSION_MINIMUM="${CMAKE_POLICY_VERSION_MINIMUM:-3.5}"
export SDL2_TOOLCHAIN="$PWD/android/sdl2-toolchain.cmake"
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86 -t x86_64 --platform 21 build --release

# Copy native libraries
echo "Copying native libraries..."
./android/copy-native-libs.sh

# Build APK with Gradle
echo "Building APK with Gradle..."
cd android
gradle assembleDebug

echo ""
echo "Build complete!"
echo "APK location: android/app/build/outputs/apk/debug/app-debug.apk"
