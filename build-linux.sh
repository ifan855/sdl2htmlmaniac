#!/bin/bash
# Build script for sdl2htmlmaniac Linux binaries
# Usage: ./build-linux.sh

set -e

echo "Building sdl2htmlmaniac for Linux..."

# Install system dependencies if needed
if command -v apt-get &> /dev/null; then
    sudo apt-get update
    sudo apt-get install -y libsdl2-dev libfontconfig1-dev
fi

# Build release binaries
echo "Building release binaries..."
cargo build --release --bins

echo ""
echo "Build complete!"
echo "Binaries:"
echo "  - target/release/sdl2htmlmaniac"
echo "  - target/release/shm-cli"
