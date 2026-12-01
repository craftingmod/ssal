use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

pub const MANAGER_FILE: &str = "surface-admin.json";
const PACKAGES_LIST_PATH: &str = "/data/system/packages.list";

#[derive(Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct AppIdentity {
    pub package_id: String,
    pub signing_cert_sha256: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RelayApp {
    pub package_name: String,
    pub uid: u32,
    pub data_dir: String,
    pub camera_socket: String,
    pub mic_socket: String,
    pub notification_socket: String,
    pub app_socket: String,
    pub cli_socket: String,
    #[serde(default)]
    pub storage_socket: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackage {
    pub package_name: String,
    pub uid: u32,
    pub data_dir: String,
    pub is_system: bool,
}

pub fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.contains('.')
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

pub fn relay_app_from_fields(package_name: &str, uid: u32, data_dir: &str) -> RelayApp {
    let dir = data_dir.trim_end_matches('/');
    RelayApp {
        package_name: package_name.to_owned(),
        uid,
        data_dir: dir.to_owned(),
        camera_socket: format!("{dir}/cache/ssal-camera.sock"),
        mic_socket: format!("{dir}/cache/ssal-mic.sock"),
        notification_socket: format!("{dir}/cache/ssal-notification.sock"),
        app_socket: format!("{dir}/cache/ssal-app.sock"),
        cli_socket: format!("{dir}/cache/ssal-cli.sock"),
        storage_socket: format!("{dir}/cache/ssal-storage.sock"),
    }
}

pub fn parse_packages_list_all(contents: &str) -> Vec<InstalledPackage> {
    let mut apps = Vec::new();
    for line in contents.lines() {
        let mut fields = line.split_whitespace();
        let Some(pkg) = fields.next() else {
            continue;
        };
        if !valid_package_name(pkg) {
            continue;
        }
        let Some(uid_str) = fields.next() else {
            continue;
        };
        let Ok(uid) = uid_str.parse::<u32>() else {
            continue;
        };
        let _debuggable = fields.next();
        let data_dir = fields
            .next()
            .filter(|dir| dir.starts_with('/'))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("/data/user/0/{pkg}"));
        let is_system = uid < 10_000;
        apps.push(InstalledPackage {
            package_name: pkg.to_owned(),
            uid,
            data_dir,
            is_system,
        });
    }
    apps.sort_by(|a, b| a.package_name.cmp(&b.package_name));
    apps.dedup_by(|a, b| a.package_name == b.package_name && a.uid == b.uid);
    apps
}

pub fn find_package(contents: &str, package_name: &str) -> Option<RelayApp> {
    let line = contents
        .lines()
        .find(|line| line.split_whitespace().next() == Some(package_name))?;
    parse_packages_list_all(line)
        .into_iter()
        .next()
        .map(|pkg| relay_app_from_fields(&pkg.package_name, pkg.uid, &pkg.data_dir))
}

pub fn list_installed_packages() -> io::Result<Vec<InstalledPackage>> {
    let packages_list = fs::read_to_string(PACKAGES_LIST_PATH).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("failed to read {PACKAGES_LIST_PATH}: {e}"),
        )
    })?;
    let output = Command::new("/system/bin/cmd")
        .args(["package", "list", "packages", "-U", "--user", "0"])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "cannot list Host user 0 packages: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let packages_for_user = String::from_utf8_lossy(&output.stdout);
    let installed: std::collections::HashMap<_, _> = packages_for_user
        .lines()
        .filter_map(|line| {
            let (name, uid) = line.strip_prefix("package:")?.split_once(" uid:")?;
            Some((name, uid.parse::<u32>().ok()?))
        })
        .collect();
    Ok(parse_packages_list_all(&packages_list)
        .into_iter()
        .filter(|app| installed.get(app.package_name.as_str()) == Some(&app.uid))
        .collect())
}

pub fn read_manager(root: &Path) -> io::Result<Option<AppIdentity>> {
    match fs::read(root.join(MANAGER_FILE)) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn parse_signers(package: &str, output: &str) -> io::Result<Option<(AppIdentity, u32)>> {
    if output.trim() == "missing" {
        return Ok(None);
    }
    let mut lines = output.lines();
    let uid = lines
        .next()
        .and_then(|line| line.parse::<u32>().ok())
        .filter(|uid| (10000..20000).contains(uid))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid Host app UID"))?;
    let mut certs: Vec<_> = lines.map(str::to_owned).collect();
    if certs.is_empty()
        || certs.iter().any(|digest| {
            digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Host signing certificates",
        ));
    }
    certs.sort_unstable();
    certs.dedup();
    Ok(Some((
        AppIdentity {
            package_id: package.into(),
            signing_cert_sha256: certs,
        },
        uid,
    )))
}

pub fn installed_identity(package: &str) -> io::Result<Option<(AppIdentity, u32)>> {
    let jar = std::env::current_exe()?.with_file_name("surface-signers.jar");
    let output = Command::new("/system/bin/app_process64")
        .env("CLASSPATH", jar)
        .args(["/system/bin", "dev.ssal.surface.SurfaceSigners", package])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "Host Package Manager ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    parse_signers(
        package,
        std::str::from_utf8(&output.stdout).map_err(io::Error::other)?,
    )
}

pub(crate) fn manager_candidate(root: &Path) -> Option<(AppIdentity, RelayApp)> {
    let identity = read_manager(root).ok().flatten()?;
    if !valid_package_name(&identity.package_id) || identity.signing_cert_sha256.is_empty() {
        return None;
    }
    let packages = fs::read_to_string(PACKAGES_LIST_PATH).ok()?;
    let app = find_package(&packages, &identity.package_id)?;
    (10000..20000).contains(&app.uid).then_some((identity, app))
}

pub(crate) fn verify_manager(root: &Path, identity: &AppIdentity, uid: u32) -> bool {
    installed_identity(&identity.package_id).is_ok_and(|installed| {
        installed.is_some_and(|(installed, installed_uid)| {
            installed == *identity && installed_uid == uid
        })
    }) && manager_is_selected(root, identity)
}

pub(crate) fn manager_is_selected(root: &Path, identity: &AppIdentity) -> bool {
    read_manager(root).is_ok_and(|selection| selection.as_ref() == Some(identity))
}

pub fn load_manager(root: &Path) -> Option<RelayApp> {
    let (identity, app) = manager_candidate(root)?;
    verify_manager(root, &identity, app.uid).then_some(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_packages_and_builds_socket_paths() {
        let contents = "\
com.example.cam 10234 0 /data/user/0/com.example.cam
com.android.shell 2000 0 /data/user/0/com.android.shell
badpkg 1000 0 /data/user/0/badpkg
";
        let all = parse_packages_list_all(contents);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].package_name, "com.android.shell");
        assert!(all[0].is_system);
        assert_eq!(all[1].package_name, "com.example.cam");
        assert!(!all[1].is_system);

        let app = find_package(contents, "com.example.cam").unwrap();
        assert_eq!(app.uid, 10234);
        assert_eq!(
            app.camera_socket,
            "/data/user/0/com.example.cam/cache/ssal-camera.sock"
        );
        assert_eq!(
            app.mic_socket,
            "/data/user/0/com.example.cam/cache/ssal-mic.sock"
        );
        assert_eq!(
            app.notification_socket,
            "/data/user/0/com.example.cam/cache/ssal-notification.sock"
        );
        assert_eq!(
            app.app_socket,
            "/data/user/0/com.example.cam/cache/ssal-app.sock"
        );
        assert_eq!(
            app.cli_socket,
            "/data/user/0/com.example.cam/cache/ssal-cli.sock"
        );
    }

    #[test]
    fn manager_identity_checks_package_and_exact_signer_set() {
        let package = "com.example.manager";
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let output = format!("10001\n{first}\n{second}\n");
        let saved = parse_signers(package, &output).unwrap();
        assert!(saved == parse_signers(package, &format!("10001\n{second}\n{first}\n")).unwrap());
        assert!(saved != parse_signers(package, &format!("10001\n{first}\n")).unwrap());
        assert!(saved != parse_signers("org.example.other", &output).unwrap());
        assert!(parse_signers(package, "missing\n").unwrap().is_none());
        assert!(parse_signers(package, "1000\n").is_err());
        assert!(parse_signers(package, "10001\nuntrusted output").is_err());
    }
}
