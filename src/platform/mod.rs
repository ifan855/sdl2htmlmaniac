//! Platform abstraction layer.
//!
//! Provides uniform access to files, fonts, and other OS resources across
//! Linux (filesystem + fontconfig) and Android (assets + JNI).

use std::path::{Path, PathBuf};

/// Read a file's contents as bytes.
///
/// On Linux/macOS/Windows: reads from the filesystem.
/// On Android: reads from app assets.
pub fn read_file(path: &str) -> std::io::Result<Vec<u8>> {
    platform_read_file(path)
}

/// Read a file's contents as a string.
pub fn read_file_to_string(path: &str) -> std::io::Result<String> {
    let bytes = read_file(path)?;
    String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Check if a file exists.
pub fn file_exists(path: &str) -> bool {
    platform_file_exists(path)
}

/// Get the parent directory of a path.
pub fn parent_dir(path: &str) -> Option<PathBuf> {
    Path::new(path).parent().map(|p| p.to_path_buf())
}

/// Join a base directory with a relative path.
pub fn join_path(base: &Path, relative: &str) -> PathBuf {
    base.join(relative)
}

/// List files in a directory (for font discovery).
/// Returns file paths.
pub fn list_dir(path: &str) -> std::io::Result<Vec<String>> {
    platform_list_dir(path)
}

// ---------------------------------------------------------------------------
// Platform-specific implementations
// ---------------------------------------------------------------------------

#[cfg(not(target_os = "android"))]
mod imp {
    use super::*;

    pub fn platform_read_file(path: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    pub fn platform_file_exists(path: &str) -> bool {
        Path::new(path).exists()
    }

    pub fn platform_list_dir(path: &str) -> std::io::Result<Vec<String>> {
        let entries = std::fs::read_dir(path)?;
        let mut result = Vec::new();
        for entry in entries {
            if let Ok(entry) = entry {
                result.push(entry.path().to_string_lossy().to_string());
            }
        }
        Ok(result)
    }
}

#[cfg(target_os = "android")]
mod imp {
    use super::*;

    pub fn platform_read_file(path: &str) -> std::io::Result<Vec<u8>> {
        // On Android, try assets first, then fall back to filesystem
        // (for files in the app's internal storage).
        if let Some(data) = crate::platform::android_assets::read_asset(path) {
            return Ok(data);
        }
        std::fs::read(path)
    }

    pub fn platform_file_exists(path: &str) -> bool {
        crate::platform::android_assets::asset_exists(path) || Path::new(path).exists()
    }

    pub fn platform_list_dir(_path: &str) -> std::io::Result<Vec<String>> {
        // Android doesn't support directory listing of assets.
        // Font discovery uses JNI instead.
        Ok(Vec::new())
    }
}

#[cfg(not(target_os = "android"))]
use imp::*;

#[cfg(target_os = "android")]
use imp::*;

#[cfg(target_os = "android")]
pub mod android_assets {
    use std::sync::OnceLock;

    /// Android asset manager, initialized once via JNI.
    static ASSET_MANAGER: OnceLock<usize> = OnceLock::new();

    /// Initialize the asset manager from native code (called from JNI).
    /// `manager` is the native AAssetManager pointer.
    pub fn init_asset_manager(manager: usize) {
        let _ = ASSET_MANAGER.set(manager);
    }

    fn get_asset_manager() -> Option<usize> {
        ASSET_MANAGER.get().copied()
    }

    /// Read a file from Android assets.
    pub fn read_asset(path: &str) -> Option<Vec<u8>> {
        let manager = get_asset_manager()?;
        unsafe { read_asset_native(manager, path) }
    }

    /// Check if an asset exists.
    pub fn asset_exists(path: &str) -> bool {
        read_asset(path).is_some()
    }

    // JNI bindings for Android asset access
    extern "C" {
        fn Java_org_libsdl_app_SDLActivity_nativeReadAsset(
            env: *mut std::ffi::c_void,
            thiz: *mut std::ffi::c_void,
            path: *const std::ffi::c_char,
        ) -> *mut u8;
    }

    unsafe fn read_asset_native(_manager: usize, _path: &str) -> Option<Vec<u8>> {
        // TODO: Implement proper JNI call to read assets
        // For now, assets are embedded at compile time via include_bytes!
        None
    }
}

#[cfg(target_os = "android")]
pub mod android_fonts {
    use super::*;

    /// Load a system font by family name using Android's font system via JNI.
    /// Returns the font file path (e.g., "/system/fonts/Roboto-Regular.ttf").
    pub fn find_system_font(family: &str, weight: &str, style: &str) -> Option<String> {
        // Android system fonts are at known paths:
        // /system/fonts/Roboto-Regular.ttf, etc.
        // We can construct the path directly for common fonts.
        let font_name = match (family.to_lowercase().as_str(), weight, style) {
            ("sans-serif" | "sans" | "arial" | "helvetica", _, _) => {
                if weight == "bold" {
                    "Roboto-Bold.ttf"
                } else if style == "italic" || style == "oblique" {
                    "Roboto-Italic.ttf"
                } else {
                    "Roboto-Regular.ttf"
                }
            }
            ("serif", _, _) => {
                if weight == "bold" {
                    "NotoSerif-Bold.ttf"
                } else {
                    "NotoSerif-Regular.ttf"
                }
            }
            ("monospace" | "monospace", _, _) => "DroidSansMono.ttf",
            _ => "Roboto-Regular.ttf",
        };
        let path = format!("/system/fonts/{}", font_name);
        if Path::new(&path).exists() {
            Some(path)
        } else {
            // Fallback: try without weight/style variation
            let fallback = format!("/system/fonts/Roboto-Regular.ttf");
            if Path::new(&fallback).exists() {
                Some(fallback)
            } else {
                None
            }
        }
    }
}
