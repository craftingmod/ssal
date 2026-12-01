use sha2::{Digest, Sha256};
use ssal::guest_policy::Plan;
use ssal::namespace_mounts::Mounts;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const MICROG_ARTIFACTS: [(&str, &[&str], &str, &str); 2] = [
    (
        "com.google.android.gms-252432036.apk",
        &["com.google.android.gms", "GmsCore"],
        "https://github.com/microg/GmsCore/releases/download/v0.3.18.252432/com.google.android.gms-252432036.apk",
        "1094fa60ace2367ac52bd08d1bd4f33fa8144ba930e355121b28234b8ebbf382",
    ),
    (
        "com.android.vending-84022636.apk",
        &["com.android.vending", "FakeStore"],
        "https://github.com/microg/GmsCore/releases/download/v0.3.18.252432/com.android.vending-84022636.apk",
        "3f1bde2f72bca746fbb53b61a32c2a85fcb026f886ee96d6fe9a05de9a6c6d5b",
    ),
];

const PRIVAPP_PERMISSIONS_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<permissions>
    <privapp-permissions package="com.google.android.gms">
        <permission name="android.permission.ACCESS_NETWORK_STATE"/>
        <permission name="android.permission.CHANGE_DEVICE_IDLE_TEMP_WHITELIST"/>
        <permission name="android.permission.DUMP"/>
        <permission name="android.permission.FAKE_PACKAGE_SIGNATURE"/>
        <permission name="android.permission.INSTALL_LOCATION_PROVIDER"/>
        <permission name="android.permission.INTERACT_ACROSS_USERS"/>
        <permission name="android.permission.LOCATION_HARDWARE"/>
        <permission name="android.permission.MANAGE_USB"/>
        <permission name="android.permission.MODIFY_PHONE_STATE"/>
        <permission name="android.permission.NETWORK_SCAN"/>
        <permission name="android.permission.PROVIDE_DEFAULT_ENABLED_CREDENTIAL_SERVICE"/>
        <permission name="android.permission.PROVIDE_REMOTE_CREDENTIALS"/>
        <permission name="android.permission.READ_PRIVILEGED_PHONE_STATE"/>
        <permission name="android.permission.REAL_GET_TASKS"/>
        <permission name="android.permission.RECEIVE_DATA_ACTIVITY_CHANGE"/>
        <permission name="android.permission.START_ACTIVITIES_FROM_BACKGROUND"/>
        <permission name="android.permission.STATUS_BAR"/>
        <permission name="android.permission.UPDATE_APP_OPS_STATS"/>
        <permission name="android.permission.UPDATE_DEVICE_STATS"/>
        <permission name="android.permission.USER_ACTIVITY"/>
        <permission name="android.permission.WATCH_APPOPS"/>
        <permission name="android.permission.WRITE_SECURE_SETTINGS"/>
    </privapp-permissions>
    <privapp-permissions package="com.android.vending">
        <permission name="android.permission.DELETE_PACKAGES"/>
        <permission name="android.permission.DUMP"/>
        <permission name="android.permission.FAKE_PACKAGE_SIGNATURE"/>
        <permission name="android.permission.INSTALL_PACKAGES"/>
        <permission name="android.permission.INTERACT_ACROSS_USERS"/>
    </privapp-permissions>
</permissions>
"#;

struct MicrogApks {
    gmscore: PathBuf,
    fakestore: Option<PathBuf>,
}

fn search_dirs(profile_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        profile_dir.join("microg"),
        Path::new(ssal::unix::ROOT).join("microg"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(module_dir) = exe.parent().and_then(Path::parent) {
            dirs.push(module_dir.join("microg"));
        }
    }
    dirs
}

fn find_apk_in_dir(dir: &Path, prefixes: &[&str]) -> io::Result<Option<PathBuf>> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let mut matches = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".apk") && prefixes.iter().any(|p| name.starts_with(p)) {
            matches.push(entry.path());
        }
    }
    matches.sort();
    Ok(matches.into_iter().next())
}

fn find_apks(dirs: &[PathBuf]) -> io::Result<MicrogApks> {
    let mut gmscore = None;
    let mut fakestore = None;
    for dir in dirs {
        if gmscore.is_none() {
            gmscore = find_apk_in_dir(dir, &["com.google.android.gms", "GmsCore"])?;
        }
        if fakestore.is_none() {
            fakestore = find_apk_in_dir(dir, &["com.android.vending", "FakeStore"])?;
        }
    }
    let gmscore = gmscore.ok_or_else(|| {
        let searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "microg enabled in profile, but GmsCore APK (com.google.android.gms*.apk) not found in: {}",
                searched.join(", ")
            ),
        )
    })?;
    Ok(MicrogApks { gmscore, fakestore })
}

fn is_enabled(profile_dir: &Path) -> io::Result<bool> {
    let profile: serde_json::Value =
        serde_json::from_slice(&fs::read(profile_dir.join("profile.json"))?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(profile
        .get("microg")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false))
}

fn set_system_label(path: &Path, context: Option<&str>) -> io::Result<()> {
    if let Some(ctx) = context {
        ssal::guest_policy::runtime::set_label(path, ctx)?;
    }
    Ok(())
}

fn sha256_hex(path: &Path) -> io::Result<String> {
    use std::fmt::Write as _;
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let mut out = String::with_capacity(64);
    for b in hash.finalize() {
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

fn download_file(url: &str, dest: &Path) -> io::Result<()> {
    let response = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(60))
        .build()
        .get(url)
        .call()
        .map_err(|e| io::Error::other(format!("HTTP download failed for {url}: {e}")))?;
    let mut reader = response.into_reader();
    let mut file = File::create(dest)?;
    io::copy(&mut reader, &mut file)?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn ensure_downloaded(root: &Path, profile_dir: &Path) -> io::Result<()> {
    if !is_enabled(profile_dir)? {
        return Ok(());
    }
    let dir = root.join("microg");
    fs::create_dir_all(&dir)?;
    for (filename, prefixes, url, expected_sha256) in MICROG_ARTIFACTS {
        if find_apk_in_dir(&dir, prefixes)?.is_some() {
            continue;
        }
        let part = dir.join(format!(".{filename}.part"));
        let target = dir.join(filename);
        let result = (|| -> io::Result<()> {
            download_file(url, &part)?;
            let actual = sha256_hex(&part)?;
            if actual != expected_sha256 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "microG SHA-256 mismatch for {filename}: expected {expected_sha256}, got {actual}"
                    ),
                ));
            }
            fs::rename(&part, &target)?;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o644))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result?;
    }
    Ok(())
}

pub(in crate::guest) fn apply(
    mounts: &mut Mounts,
    root: &Path,
    profile_dir: &Path,
    policy: Option<&Plan>,
) -> io::Result<()> {
    if !is_enabled(profile_dir)? {
        return Ok(());
    }
    let apks = match find_apks(&search_dirs(profile_dir)) {
        Ok(apks) => apks,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            println!("Guest microG: APK not found; treating microg as false");
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let system_label = policy
        .map(|plan| plan.context("system_file", false))
        .transpose()?;

    let parent = root
        .parent()
        .ok_or_else(|| io::Error::other("Guest root has no parent"))?;
    let overlay_dir = parent.join("selinux-overlay");
    let stage = if overlay_dir.is_dir() {
        overlay_dir.join("microg")
    } else {
        parent.join("microg-stage")
    };
    fs::create_dir_all(&stage)?;
    fs::set_permissions(&stage, fs::Permissions::from_mode(0o755))?;

    let mut apps = vec![("GmsCore", apks.gmscore.as_path())];
    if let Some(fakestore) = &apks.fakestore {
        apps.push(("FakeStore", fakestore.as_path()));
    }
    mount_privileged_apps(mounts, root, &stage, &apps,
        "privapp-permissions-microg.xml", PRIVAPP_PERMISSIONS_XML, system_label.as_deref())?;
    println!("Guest microG: mounted GmsCore{} (ro)", if apks.fakestore.is_some() { " + FakeStore" } else { "" });
    Ok(())
}

pub(in crate::guest) fn mount_privileged_apps(
    mounts: &mut Mounts,
    root: &Path,
    stage: &Path,
    apps: &[(&str, &Path)],
    xml_name: &str,
    permissions_xml: &str,
    system_label: Option<&str>,
) -> io::Result<()> {
    let priv_app_dir = crate::guest::mount::guest_path(root, "system/priv-app")?;
    let perms_dir = crate::guest::mount::guest_path(root, "system/etc/permissions")?;

    for &(app_name, src_apk) in apps {
        let target_dir = priv_app_dir.join(app_name);
        if let Ok(meta) = fs::symlink_metadata(&target_dir) {
            if !meta.is_dir() || fs::read_dir(&target_dir)?.next().is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!(
                        "Guest app target already exists in system: {}",
                        target_dir.display()
                    ),
                ));
            }
        } else {
            fs::create_dir(&target_dir)?;
        }
        let staged_dir = stage.join("priv-app").join(app_name);
        fs::create_dir_all(&staged_dir)?;
        fs::set_permissions(&staged_dir, fs::Permissions::from_mode(0o755))?;
        set_system_label(&staged_dir, system_label)?;

        let staged_apk = staged_dir.join(format!("{app_name}.apk"));
        fs::copy(src_apk, &staged_apk)?;
        fs::set_permissions(&staged_apk, fs::Permissions::from_mode(0o644))?;
        set_system_label(&staged_apk, system_label)?;

        fs::set_permissions(&target_dir, fs::Permissions::from_mode(0o755))?;
        set_system_label(&target_dir, system_label)?;
        mounts.bind(&staged_dir, &target_dir, true, false)?;
    }

    let target_xml = perms_dir.join(xml_name);
    if let Ok(meta) = fs::symlink_metadata(&target_xml) {
        if !meta.is_file() || meta.len() != 0 {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "Guest app permissions XML already exists in system: {}",
                    target_xml.display()
                ),
            ));
        }
    } else {
        File::create(&target_xml)?;
    }
    let staged_xml_dir = stage.join("etc/permissions");
    fs::create_dir_all(&staged_xml_dir)?;
    let staged_xml = staged_xml_dir.join(xml_name);
    fs::write(&staged_xml, permissions_xml)?;
    fs::set_permissions(&staged_xml, fs::Permissions::from_mode(0o644))?;
    set_system_label(&staged_xml, system_label)?;

    fs::set_permissions(&target_xml, fs::Permissions::from_mode(0o644))?;
    set_system_label(&target_xml, system_label)?;
    mounts.bind(&staged_xml, &target_xml, true, false)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_versioned_microg_apks_in_search_dirs() -> io::Result<()> {
        let base = std::env::temp_dir().join(format!("ssal-microg-test-{}", std::process::id()));
        let dir1 = base.join("profile/microg");
        let dir2 = base.join("global/microg");
        fs::create_dir_all(&dir1)?;
        fs::create_dir_all(&dir2)?;
        fs::write(dir2.join("com.google.android.gms-252432036.apk"), b"gms")?;
        fs::write(dir2.join("com.android.vending-84022636.apk"), b"vending")?;

        let found = find_apks(&[dir1, dir2.clone()])?;
        assert_eq!(
            found.gmscore,
            dir2.join("com.google.android.gms-252432036.apk")
        );
        assert_eq!(
            found.fakestore,
            Some(dir2.join("com.android.vending-84022636.apk"))
        );

        fs::remove_dir_all(base)?;
        Ok(())
    }
}
