use serde::Deserialize;
use ssal::namespace_mounts::{guest_path, require_private_mounts, Mounts};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{chown, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const CA_FILE: &str = "0f4ed297.0";
const APEX_STORE: &str = "apex/com.android.conscrypt/cacerts";
const LEGACY_STORE: &str = "system/etc/security/cacerts";
const MAX_CERT_BYTES: u64 = 64 * 1024;
const ADGUARD_CN: &[u8] = b"\x06\x03\x55\x04\x03\x0c\x13AdGuard Personal CA";

#[derive(Deserialize)]
struct Profile {
    #[serde(default)]
    adguard_ca: bool,
    #[serde(default)]
    adguard_proxy: bool,
}

fn read_profile(profile_dir: &Path) -> io::Result<Profile> {
    Ok(serde_json::from_slice(&fs::read(
        profile_dir.join("profile.json"),
    )?)?)
}

pub(crate) fn proxy_enabled(profile_dir: &Path) -> io::Result<bool> {
    Ok(read_profile(profile_dir)?.adguard_proxy)
}

pub(crate) fn read_configured_ca(profile_dir: &Path) -> io::Result<Option<Vec<u8>>> {
    if !read_profile(profile_dir)?.adguard_ca {
        return Ok(None);
    }
    for store in [APEX_STORE, LEGACY_STORE] {
        let path = Path::new("/").join(store).join(CA_FILE);
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            return Err(io::Error::other(format!(
                "invalid Host CA file {}",
                path.display()
            )));
        }
        let bytes = read_certificate(file)?;
        // shortcut: NoMount DER and the AdGuard Personal CA hash only, extend if another format is needed.
        if bytes.first() != Some(&0x30)
            || !bytes
                .windows(ADGUARD_CN.len())
                .any(|part| part == ADGUARD_CN)
        {
            return Err(io::Error::other(format!(
                "expected DER AdGuard Personal CA at {}",
                path.display()
            )));
        }
        return Ok(Some(bytes));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("adguard_ca is enabled but Host NoMount CA {CA_FILE} is missing"),
    ))
}

fn read_certificate(file: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_CERT_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_CERT_BYTES {
        return Err(io::Error::other("invalid CA file size"));
    }
    Ok(bytes)
}

pub(crate) fn install(mounts: &mut Mounts, root: &Path, ca: &[u8]) -> io::Result<()> {
    require_private_mounts(&fs::read_to_string("/proc/self/mountinfo")?)?;
    let mut candidates = vec![APEX_STORE.to_owned(), LEGACY_STORE.to_owned()];
    for entry in fs::read_dir(root.join("apex"))? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str() {
            if name.starts_with("com.android.conscrypt@") {
                candidates.push(format!("apex/{name}/cacerts"));
            }
        }
    }
    let mut installed = BTreeSet::new();
    for candidate in candidates {
        let path = match guest_path(root, &candidate) {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if installed.insert(path.clone()) {
            install_store(mounts, &path, ca)?;
            println!("Guest AdGuard CA: /{candidate}/{CA_FILE}");
        }
    }
    if installed.is_empty() {
        return Err(io::Error::other("Guest CA store missing"));
    }
    Ok(())
}

struct GuestCertificate {
    name: OsString,
    bytes: Vec<u8>,
    mode: u32,
    uid: u32,
    gid: u32,
    label: String,
}

fn install_store(mounts: &mut Mounts, path: &Path, ca: &[u8]) -> io::Result<()> {
    let directory = File::open(path)?;
    let metadata = directory.metadata()?;
    let directory_label = ssal::unix::image_context(&directory)?;
    let mut certs = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Err(io::Error::other("unexpected entry in Guest CA store"));
        }
        let file = File::open(entry.path())?;
        let metadata = file.metadata()?;
        let label = ssal::unix::image_context(&file)?;
        let bytes = read_certificate(file)?;
        certs.push(GuestCertificate {
            name: entry.file_name(),
            bytes,
            mode: metadata.mode() & 0o777,
            uid: metadata.uid(),
            gid: metadata.gid(),
            label,
        });
    }
    if let Some(existing) = certs.iter().find(|cert| cert.name == CA_FILE) {
        if existing.bytes == ca {
            return Ok(());
        }
        return Err(io::Error::other(format!(
            "Guest CA collision at {}",
            path.join(CA_FILE).display()
        )));
    }
    let label = certs
        .first()
        .ok_or_else(|| io::Error::other("empty Guest CA store"))?
        .label
        .clone();
    certs.push(GuestCertificate {
        name: CA_FILE.into(),
        bytes: ca.to_vec(),
        mode: 0o644,
        uid: 0,
        gid: 0,
        label,
    });
    mounts.attach(
        Path::new("tmpfs"),
        path,
        Some("tmpfs"),
        libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
        &format!(
            "mode={:o},uid={},gid={}",
            metadata.mode() & 0o777,
            metadata.uid(),
            metadata.gid()
        ),
    )?;
    ssal::guest_policy::runtime::set_label(path, &directory_label)?;
    for cert in certs {
        let destination = path.join(cert.name);
        fs::write(&destination, cert.bytes)?;
        chown(&destination, Some(cert.uid), Some(cert.gid))?;
        fs::set_permissions(&destination, fs::Permissions::from_mode(cert.mode))?;
        ssal::guest_policy::runtime::set_label(&destination, &cert.label)?;
    }
    // The existing system seal remounts these Guest-only tmpfs mounts read-only.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Profile;

    #[test]
    fn the_adguard_ca_is_opt_in_and_requires_a_boolean() {
        assert!(
            !serde_json::from_str::<Profile>(r#"{"name":"existing"}"#)
                .unwrap()
                .adguard_ca
        );
        assert!(
            serde_json::from_str::<Profile>(r#"{"adguard_ca":true}"#)
                .unwrap()
                .adguard_ca
        );
        assert!(serde_json::from_str::<Profile>(r#"{"adguard_ca":"true"}"#).is_err());
    }
}
