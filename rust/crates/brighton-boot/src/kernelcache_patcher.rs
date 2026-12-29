//! Changes to the kernelcache's own data, made in the copy loaded into iOS RAM.
//! Each is a same-length edit of the prelinked kexts' Info.plist XML
//! (`__PRELINK_INFO`), which the kernel parses at boot, so nothing else in the
//! image moves. Ported from `engine/boot/KernelcachePatcher.swift`.

/// Changes to the kernelcache's own data.
pub struct KernelcachePatcher;

impl KernelcachePatcher {
    /// AppleCLCD's personality names its backlight by `BacklightMatching`
    /// (`IOPropertyMatch` `backlight-control`), and it looks for one with
    /// `getMatchingServices`, a scan of the whole I/O registry, each time it
    /// turns the backlight off or on, over and over while the panel powers
    /// down. The one service that would match, AppleARMBacklight, never
    /// registers here: before it does, it waits for the `IONVRAM` resource to
    /// restore the saved brightness, and NVRAM lives in the NAND this iPod
    /// doesn't have. So every scan comes up empty, and they took most of the
    /// time to go to sleep and nearly all of the time to shut down.
    ///
    /// Renaming the key leaves AppleCLCD knowing up front that it has no
    /// backlight, how it ends up anyway ("Where is my backlight?"), without
    /// searching.
    pub fn skip_backlight_search(mach_o: &mut [u8]) {
        let personality =
            "<key>AppleCLCD-8930X</key><dict><key>IOClass</key><string>AppleCLCD</string><key>";
        let original = format!("{personality}BacklightMatching</key>");
        let replacement = format!("{personality}NoBacklightSearch</key>");
        Self::replace(original.as_bytes(), replacement.as_bytes(), mach_o);
    }

    fn replace(original: &[u8], replacement: &[u8], data: &mut [u8]) {
        assert_eq!(
            original.len(),
            replacement.len(),
            "kernelcache patches keep lengths"
        );
        if original.is_empty() || data.len() < original.len() {
            return;
        }
        if let Some(offset) = data.windows(original.len()).position(|window| window == original) {
            data[offset..offset + replacement.len()].copy_from_slice(replacement);
        }
    }
}

/// Free-function alias for `KernelcachePatcher::skip_backlight_search`.
pub fn skip_backlight_search(mach_o: &mut [u8]) {
    KernelcachePatcher::skip_backlight_search(mach_o)
}
