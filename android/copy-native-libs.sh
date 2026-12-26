#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

copy_native_libs() {
    local triple="$1"
    local abi="$2"
    local dest="android/app/src/main/jniLibs/$abi"

    mkdir -p "$dest"
    cp "target/$triple/release/libsdl2htmlmaniac.so" "$dest/"
    find "target/$triple/release/build" \
        \( -name 'libSDL2*.so*' -o -name 'libhidapi*.so*' \) \
        -exec cp -a {} "$dest/" \;
}

copy_native_libs aarch64-linux-android arm64-v8a
copy_native_libs armv7-linux-androideabi armeabi-v7a
copy_native_libs i686-linux-android x86
copy_native_libs x86_64-linux-android x86_64
