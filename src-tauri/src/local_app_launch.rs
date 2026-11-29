//! User-confirmed macOS application launch. Never delegate a bundle or program
//! to the generic document opener, and never launch a bundle's binary directly.

use super::{canonical_target, dangerous_extension, run_opener};
use crate::remote;
use std::{
    fs::{self, Metadata, OpenOptions},
    io::{Cursor, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) fn is_app_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

#[derive(Debug, PartialEq, Eq)]
struct Stamp(u64, u64, u64, u32, i64, i64, i64, i64);
impl From<Metadata> for Stamp {
    fn from(m: Metadata) -> Self {
        Self(
            m.dev(),
            m.ino(),
            m.len(),
            m.mode(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct AppTarget {
    original: PathBuf,
    bundle: PathBuf,
    bundle_stamp: Stamp,
    plist_stamp: Stamp,
    executable_stamp: Stamp,
}

pub(super) fn validate_bundle(path: &Path) -> Result<AppTarget, String> {
    const MAX_PLIST: u64 = 1024 * 1024;
    let (bundle, md) = canonical_target(path)?;
    let invalid = "Not a macOS application bundle. Use ‘在 Finder 中显示’ to inspect it";
    // Only the root of a real .app directory enters this route. No symlink
    // leaf, nested apps, files inside apps, installers or custom programs.
    let safe_bundle_path = |p: &Path| {
        p.is_absolute()
            && is_app_path(p)
            && p.parent()
                .is_some_and(|parent| !dangerous_extension(parent))
    };
    if !md.is_dir()
        || !safe_bundle_path(path)
        || !safe_bundle_path(&bundle)
        || !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
    {
        return Err(invalid.into());
    }
    for dir in ["Contents", "Contents/MacOS"] {
        if !fs::symlink_metadata(bundle.join(dir)).is_ok_and(|m| m.is_dir()) {
            return Err(invalid.into());
        }
    }
    let info = bundle.join("Contents/Info.plist");
    let info_md = fs::symlink_metadata(&info).map_err(|_| invalid)?;
    if !info_md.is_file() || info_md.len() > MAX_PLIST {
        return Err(invalid.into());
    }
    let mut bytes = Vec::new();
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&info)
        .map_err(|_| invalid)?;
    let plist_stamp = Stamp::from(info_md);
    if Stamp::from(file.metadata().map_err(|_| invalid)?) != plist_stamp {
        return Err(invalid.into());
    }
    file.take(MAX_PLIST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid)?;
    if bytes.len() as u64 > MAX_PLIST {
        return Err(invalid.into());
    }
    let plist = plist::Value::from_reader(Cursor::new(bytes)).map_err(|_| invalid)?;
    let plist = plist.as_dictionary().ok_or(invalid)?;
    if plist
        .get("CFBundlePackageType")
        .and_then(plist::Value::as_string)
        != Some("APPL")
    {
        return Err(invalid.into());
    }
    let exe = plist
        .get("CFBundleExecutable")
        .and_then(plist::Value::as_string)
        .ok_or(invalid)?;
    if exe.is_empty()
        || exe == "."
        || exe == ".."
        || exe.contains(['/', '\\'])
        || exe.chars().any(char::is_control)
    {
        return Err(invalid.into());
    }
    let exe_md =
        fs::symlink_metadata(bundle.join("Contents/MacOS").join(exe)).map_err(|_| invalid)?;
    if !exe_md.is_file() || exe_md.permissions().mode() & 0o111 == 0 {
        return Err(invalid.into());
    }
    Ok(AppTarget {
        original: path.to_owned(),
        bundle,
        bundle_stamp: md.into(),
        plist_stamp,
        executable_stamp: exe_md.into(),
    })
}

pub(super) fn check_source(epoch: u64) -> Result<(), String> {
    if remote::local_source_epoch() == Some(epoch) {
        Ok(())
    } else {
        Err("Session source changed. No application was opened".into())
    }
}

static CONFIRMING: AtomicBool = AtomicBool::new(false);
struct Confirmation;
impl Drop for Confirmation {
    fn drop(&mut self) {
        CONFIRMING.store(false, Ordering::Release);
    }
}

fn native_confirm(path: &Path) -> Result<bool, String> {
    use objc2::{rc::autoreleasepool, MainThreadMarker};
    use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn};
    use objc2_foundation::NSString;
    let mtm = MainThreadMarker::new().ok_or("Confirmation requires the main thread")?;
    autoreleasepool(|_| {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("打开这个应用？"));
        alert.setInformativeText(&NSString::from_str(&format!(
            "会话链接要求 macOS 启动以下应用。请只打开你信任的应用。\n\n{}",
            path.display()
        )));
        alert
            .addButtonWithTitle(&NSString::from_str("取消"))
            .setKeyEquivalent(&NSString::from_str("\u{1b}"));
        alert
            .addButtonWithTitle(&NSString::from_str("打开应用"))
            .setKeyEquivalent(&NSString::from_str(""));
        Ok(alert.runModal() == NSAlertSecondButtonReturn)
    })
}

fn finish(
    target: AppTarget,
    confirmed: bool,
    epoch: u64,
    opener: impl FnOnce(Command) -> Result<(), String>,
) -> Result<String, String> {
    if !confirmed {
        return Ok(String::new()); // Cancel is not an error or launch.
    }
    check_source(epoch)?;
    if validate_bundle(&target.original)? != target {
        return Err(
            "Application changed during confirmation. Click the link to review it again".into(),
        );
    }
    check_source(epoch)?;
    let mut command = Command::new("/usr/bin/open");
    command.arg("--").arg(&target.bundle);
    opener(command)?;
    Ok(target.bundle.to_string_lossy().into_owned())
}

pub(super) async fn confirm_and_open(
    app: tauri::AppHandle,
    target: AppTarget,
    epoch: u64,
) -> Result<String, String> {
    if CONFIRMING.swap(true, Ordering::AcqRel) {
        return Err("An application confirmation is already open".into());
    }
    let guard = Confirmation;
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    app.run_on_main_thread(move || {
        let approved = check_source(epoch).and_then(|()| native_confirm(&target.bundle));
        let _ = tx.try_send((approved, target, guard));
    })
    .map_err(|e| format!("Cannot show application confirmation: {e}"))?;
    let (approved, target, guard) = rx
        .recv()
        .await
        .ok_or("Application confirmation did not complete")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        finish(target, approved?, epoch, run_opener)
    })
    .await
    .map_err(|e| format!("Application launch task failed: {e}"))?
}

#[cfg(test)]
mod local_app_launch_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct BundleFixture(PathBuf);
    impl BundleFixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "viewer-app-launch-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn make_bundle(&self, path: &Path) -> PathBuf {
            let path = self.0.join(path);
            let exe = path.join("Contents/MacOS/test fixture");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(&exe, "not a binary; inspect command only").unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
            let mut info = plist::Dictionary::new();
            info.insert("CFBundleExecutable".into(), "test fixture".into());
            info.insert("CFBundlePackageType".into(), "APPL".into());
            plist::Value::Dictionary(info)
                .to_file_binary(path.join("Contents/Info.plist"))
                .unwrap();
            path
        }
    }
    impl Drop for BundleFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn default_document_opener_never_opens_an_app_and_cancel_is_noop() {
        let fixture = BundleFixture::new();
        let bundle = fixture.make_bundle(Path::new("图片 viewer.APP"));
        assert!(super::super::validate_target(&bundle).is_err());
        let target = validate_bundle(&bundle).unwrap();
        assert_eq!(
            finish(target, false, u64::MAX, |_| panic!(
                "cancel must not launch"
            ))
            .unwrap(),
            ""
        );
    }

    #[test]
    fn confirmed_open_is_literal_and_refuses_changed_target_or_source() {
        let fixture = BundleFixture::new();
        let bundle = fixture.make_bundle(Path::new("-中文 $(not a shell).app"));
        let epoch = remote::local_source_epoch().unwrap();
        let launched = finish(validate_bundle(&bundle).unwrap(), true, epoch, |command| {
            assert_eq!(command.get_program(), "/usr/bin/open");
            let absolute = bundle.canonicalize().unwrap();
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                [std::ffi::OsStr::new("--"), absolute.as_os_str()]
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(Path::new(&launched), bundle.canonicalize().unwrap());
        assert!(finish(
            validate_bundle(&bundle).unwrap(),
            true,
            epoch.wrapping_add(1),
            |_| panic!("stale source must not launch")
        )
        .is_err());
        let old = validate_bundle(&bundle).unwrap();
        fs::write(
            bundle.join("Contents/MacOS/test fixture"),
            "changed and longer executable",
        )
        .unwrap();
        assert!(finish(old, true, epoch, |_| panic!(
            "changed target must not launch"
        ))
        .is_err());
    }

    #[test]
    fn misleading_names_nested_bundles_and_symlinks_fail_validation() {
        use std::os::unix::fs::symlink;
        let fixture = BundleFixture::new();
        let bundle = fixture.make_bundle(Path::new("real.app"));
        let link = fixture.0.join("alias.app");
        symlink(&bundle, &link).unwrap();
        let nested = fixture.make_bundle(Path::new("outer.app/Contents/Helpers/sub.app"));
        let installer = fixture.make_bundle(Path::new("package.pkg"));
        let fake = fixture.0.join("fake.app");
        fs::create_dir(&fake).unwrap();
        let plain = fixture.0.join("ordinary.app");
        fs::write(&plain, "not a bundle").unwrap();
        let exe = bundle.join("Contents/MacOS/test fixture");
        for denied in [link, nested, installer, fake, plain, exe.clone()] {
            assert!(validate_bundle(&denied).is_err(), "{}", denied.display());
        }
        fs::remove_file(&exe).unwrap();
        symlink("/usr/bin/true", &exe).unwrap();
        assert!(validate_bundle(&bundle).is_err());
    }
}
