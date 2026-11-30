use super::atomic;
use sha2::{Digest, Sha256};
use ssal::unix::valid_image_name;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
#[derive(serde::Serialize)]
pub(super) struct ImageStatus {
    pub name: String,
    pub id: String,
    pub android_version: Option<String>,
    pub sha256: Option<String>,
}

fn parse_build_prop_version(contents: &str) -> Option<String> {
    contents
        .lines()
        .find_map(|line| line.strip_prefix("ro.system.build.version.release="))
        .or_else(|| {
            contents
                .lines()
                .find_map(|line| line.strip_prefix("ro.build.version.release="))
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn probe_android_version(root: &Path, image_path: &Path) -> Option<String> {
    if !image_path.is_file() {
        return None;
    }
    let run_dir = root.join("run");
    if fs::create_dir_all(&run_dir).is_err() {
        return None;
    }
    let mount_dir = run_dir.join(format!(".probe-img-{}", std::process::id()));
    let _ = fs::remove_dir(&mount_dir);
    if fs::create_dir(&mount_dir).is_err() {
        return None;
    }
    let result = (|| -> Option<String> {
        let nodes = crate::guest::mount::loop_device::LoopNodes::new(run_dir.clone()).ok()?;
        let (loop_file, loop_dev) =
            crate::guest::mount::loop_device::loop_device(image_path, true, &nodes).ok()?;
        let mut mounted = false;
        let version = (|| -> Option<String> {
            crate::guest::mount::loop_device::mount_image(&loop_dev, &mount_dir, true).ok()?;
            mounted = true;
            let prop_path = [mount_dir.join("system/build.prop"), mount_dir.join("build.prop")]
                .into_iter()
                .find(|path| path.is_file())?;
            let contents = fs::read_to_string(prop_path).ok()?;
            parse_build_prop_version(&contents)
        })();
        if mounted {
            if let Ok(c_target) = crate::guest::mount::loop_device::cpath(&mount_dir) {
                unsafe { libc::umount2(c_target.as_ptr(), libc::MNT_DETACH) };
            }
        }
        drop(loop_file);
        drop(nodes);
        version
    })();
    let _ = fs::remove_dir(&mount_dir);
    result
}

pub(super) fn register(
    root: &Path,
    fd: OwnedFd,
    id: &str,
    image_name: &str,
    label: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<String> {
    let mut input = File::from(fd);
    let meta = input.metadata()?;
    if !meta.is_file() || meta.len() < 2048 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "source must be a raw ext4 regular file",
        ));
    }
    let cpath = std::ffi::CString::new(root.join("images").as_os_str().as_encoded_bytes()).unwrap();
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(cpath.as_ptr(), &mut stats) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if (stats.f_bavail as u128) * (stats.f_frsize as u128) < meta.len() as u128 + 16 * 1024 * 1024 {
        return Err(io::Error::other("insufficient free space"));
    }
    input.seek(SeekFrom::Start(1080))?;
    let mut magic = [0; 2];
    input.read_exact(&mut magic)?;
    if magic != [0x53, 0xef] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported image: expected raw ext4 (convert sparse or compressed images first)",
        ));
    }
    input.seek(SeekFrom::Start(0))?;
    let temp = root.join("images").join(format!(".tmp-{id}"));
    fs::create_dir(&temp)?;
    let result = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temp.join("system.img"))?;
        label(&out)?;
        let mut hash = Sha256::new();
        let mut buf = vec![0; 1024 * 1024];
        let mut size = 0u64;
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            hash.update(&buf[..n]);
            size += n as u64;
        }
        if size != meta.len() {
            return Err(io::Error::other("source changed during copy"));
        }
        out.sync_all()?;
        let digest = hash
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let android_version = probe_android_version(root, &temp.join("system.img"));
        let manifest = serde_json::json!({"id": id, "image_name": image_name, "format": "raw-ext4", "sha256": digest, "size": size, "android_version": android_version, "profile": null});
        atomic(
            &temp.join("manifest.json"),
            serde_json::to_string_pretty(&manifest)?.as_bytes(),
        )?;
        File::open(&temp)?.sync_all()?;
        fs::rename(&temp, root.join("images").join(id))?;
        File::open(root.join("images"))?.sync_all()?;
        atomic(
            &root.join("state/image-refs").join(image_name),
            id.as_bytes(),
        )?;
        Ok(format!("registered image {image_name} ({id}, sha256 {digest}); ext4 magic checked, filesystem and Android compatibility not yet verified"))
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temp);
    }
    result
}
pub(super) fn migrate_legacy_image(root: &Path) -> io::Result<()> {
    let legacy = root.join("state/lineage-image");
    let destination = root.join("state/image-refs/lineage");
    if !destination.exists() {
        match fs::read(legacy) {
            Ok(data) => atomic(&destination, &data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
pub(super) fn image_list(root: &Path) -> io::Result<Vec<ImageStatus>> {
    let mut images = Vec::new();
    for entry in fs::read_dir(root.join("state/image-refs"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if valid_image_name(&name) && entry.file_type()?.is_file() {
            let id = fs::read_to_string(entry.path())?.trim().to_string();
            let image_dir = root.join("images").join(&id);
            let manifest_path = image_dir.join("manifest.json");
            let mut manifest = fs::read(&manifest_path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
            let mut android_version = manifest
                .as_ref()
                .and_then(|m| m.get("android_version"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            if android_version.is_none() {
                if let Some(probed) = probe_android_version(root, &image_dir.join("system.img")) {
                    android_version = Some(probed.clone());
                    if let Some(ref mut m) = manifest {
                        m["android_version"] = serde_json::Value::String(probed);
                        if let Ok(bytes) = serde_json::to_vec_pretty(m) {
                            let _ = atomic(&manifest_path, &bytes);
                        }
                    }
                }
            }
            let sha256 = manifest
                .as_ref()
                .and_then(|m| m.get("sha256"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            images.push(ImageStatus {
                name,
                id,
                android_version,
                sha256,
            });
        }
    }
    images.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(images)
}

pub(super) fn remove_image(root: &Path, image_name: &str) -> io::Result<String> {
    if !valid_image_name(image_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid image name",
        ));
    }
    let ref_path = root.join("state/image-refs").join(image_name);
    let id = match fs::read_to_string(&ref_path) {
        Ok(raw) => raw.trim().to_string(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("image '{image_name}' not found"),
            ));
        }
        Err(e) => return Err(e),
    };
    if !valid_image_name(&id) {
        return Err(io::Error::other(format!(
            "invalid image reference id for '{image_name}'"
        )));
    }

    let mut referencing_profiles = Vec::new();
    let guests_dir = root.join("guests");
    if guests_dir.is_dir() {
        for entry in fs::read_dir(&guests_dir)? {
            let entry = entry?;
            let profile_name = entry.file_name().to_string_lossy().into_owned();
            if !valid_image_name(&profile_name) || !entry.file_type()?.is_dir() {
                continue;
            }
            let manifest_path = entry.path().join("profile.json");
            let Ok(bytes) = fs::read(&manifest_path) else {
                continue;
            };
            let Ok(profile) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                continue;
            };
            if profile.get("image_id").and_then(|v| v.as_str()) == Some(id.as_str()) {
                referencing_profiles.push(profile_name);
            }
        }
    }
    referencing_profiles.sort();
    if !referencing_profiles.is_empty() {
        return Err(io::Error::other(format!(
            "image {image_name} ({id}) is referenced by profile(s): {}",
            referencing_profiles.join(", ")
        )));
    }

    let mut other_ref_uses_id = false;
    for entry in fs::read_dir(root.join("state/image-refs"))? {
        let entry = entry?;
        let other_name = entry.file_name().to_string_lossy().into_owned();
        if other_name == image_name || !valid_image_name(&other_name) || !entry.file_type()?.is_file() {
            continue;
        }
        if fs::read_to_string(entry.path())
            .map(|raw| raw.trim() == id)
            .unwrap_or(false)
        {
            other_ref_uses_id = true;
            break;
        }
    }

    fs::remove_file(&ref_path)?;
    if !other_ref_uses_id {
        let image_dir = root.join("images").join(&id);
        if image_dir.exists() {
            fs::remove_dir_all(&image_dir)?;
        }
    }

    Ok(format!("removed image {image_name} ({id})"))
}

#[cfg(test)]
mod tests {
    use super::super::now;
    use super::*;
    #[test]
    fn names_registration_and_legacy_migration() -> io::Result<()> {
        for name in ["", ".", "..", "../escape", "a/b", "a.b", "space name"] {
            assert!(!valid_image_name(name));
        }
        assert!(valid_image_name("Lineage_23-test"));
        assert!(!valid_image_name(&"a".repeat(65)));

        let root = std::env::temp_dir().join(format!("ssal-test-{}-{}", std::process::id(), now()));
        fs::create_dir_all(root.join("images"))?;
        fs::create_dir_all(root.join("state/image-refs"))?;
        fs::write(root.join("state/lineage-image"), "old-id")?;
        migrate_legacy_image(&root)?;
        assert_eq!(
            fs::read_to_string(root.join("state/image-refs/lineage"))?,
            "old-id"
        );

        let source = root.join("source.img");
        let mut bytes = vec![0u8; 4096];
        bytes[1080..1082].copy_from_slice(&[0x53, 0xef]);
        fs::write(&source, bytes)?;
        register(&root, File::open(&source)?.into(), "first", "alpha", |_| {
            Ok(())
        })?;
        register(&root, File::open(&source)?.into(), "second", "beta", |_| {
            Ok(())
        })?;
        register(&root, File::open(&source)?.into(), "third", "alpha", |_| {
            Ok(())
        })?;
        assert!(register(
            &root,
            File::open(&source)?.into(),
            "failed",
            "alpha",
            |_| Err(io::Error::other("label failed"))
        )
        .is_err());
        assert!(!root.join("images/.tmp-failed").exists());
        assert_eq!(
            fs::read_to_string(root.join("state/image-refs/alpha"))?,
            "third"
        );
        assert_eq!(
            fs::read_to_string(root.join("state/image-refs/beta"))?,
            "second"
        );
        assert_eq!(
            fs::read_to_string(root.join("state/image-refs/lineage"))?,
            "old-id"
        );
        fs::write(root.join("state/image-refs/lineage"), "new-id")?;
        migrate_legacy_image(&root)?;
        assert_eq!(
            fs::read_to_string(root.join("state/image-refs/lineage"))?,
            "new-id"
        );

        // Removing beta fails if a profile references its image_id ("second").
        fs::create_dir_all(root.join("guests/p1"))?;
        fs::write(
            root.join("guests/p1/profile.json"),
            r#"{"version":3,"name":"p1","image_name":"beta","image_id":"second"}"#,
        )?;
        let err = remove_image(&root, "beta").unwrap_err();
        assert!(err.to_string().contains("p1"), "{err}");
        assert!(root.join("state/image-refs/beta").exists());
        assert!(root.join("images/second").exists());

        // Once the referencing profile is gone, remove_image removes the ref and image dir.
        fs::remove_dir_all(root.join("guests/p1"))?;
        let removed = remove_image(&root, "beta")?;
        assert!(removed.contains("beta"));
        assert!(!root.join("state/image-refs/beta").exists());
        assert!(!root.join("images/second").exists());

        fs::remove_dir_all(root)?;
        Ok(())
    }
}
