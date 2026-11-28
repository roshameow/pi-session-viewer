//! Native media type fallback, not a generic "whatever Launch Services opens" rule.
use std::path::Path;

#[cfg(target_os = "macos")]
pub(super) fn is_known_media(path: &Path) -> bool {
    use objc2::rc::autoreleasepool;
    #[allow(deprecated)]
    use objc2_foundation::NSURLTypeIdentifierKey;
    use objc2_foundation::{NSString, NSURL};

    // Use the legacy UTI API to avoid raising the app's macOS deployment target.
    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn UTTypeConformsTo(uti: *const NSString, parent: *const NSString) -> u8;
    }

    let Some(path) = path.to_str() else {
        return false;
    };
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), false);
        let mut value = None;
        // SAFETY: documented resource key returns an NSString; check the
        // object type before using it. NSURL provides metadata, not file bytes.
        #[allow(deprecated)]
        if unsafe { url.getResourceValue_forKey_error(&mut value, NSURLTypeIdentifierKey) }.is_err()
        {
            return false;
        }
        let Some(uti) = value.and_then(|obj| obj.downcast::<NSString>().ok()) else {
            return false;
        };
        let id = uti.to_string();
        if id.starts_with("dyn.") {
            return false;
        }
        let conforms = |id| {
            let parent = NSString::from_str(id);
            // SAFETY: NSString and CFString are toll-free bridged; the two
            // borrowed objects outlive the call. CoreServices Boolean is u8.
            unsafe { UTTypeConformsTo(&*uti, &*parent) != 0 }
        };
        ![
            "public.executable",
            "public.script",
            "com.apple.package",
            "public.archive",
        ]
        .into_iter()
        .any(conforms)
            && ["public.image", "public.audio", "public.movie"]
                .into_iter()
                .any(conforms)
    })
}

#[cfg(not(target_os = "macos"))]
pub(super) fn is_known_media(_path: &Path) -> bool {
    false
}
