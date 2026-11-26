use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

pub const RELAY_ALLOW_FILE: &str = "state/relay-allow.json";
const PACKAGES_LIST_PATH: &str = "/data/system/packages.list";
static ALLOW_LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RelayApp {
    pub package_name: String,
    pub uid: u32,
    pub data_dir: String,
    pub camera_socket: String,
    pub mic_socket: String,
    pub cli_socket: String,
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
        cli_socket: format!("{dir}/cache/ssal-cli.sock"),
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
    parse_packages_list_all(contents)
        .into_iter()
        .find(|pkg| pkg.package_name == package_name)
        .map(|pkg| relay_app_from_fields(&pkg.package_name, pkg.uid, &pkg.data_dir))
}

pub fn list_installed_packages() -> io::Result<Vec<InstalledPackage>> {
    let packages_list = fs::read_to_string(PACKAGES_LIST_PATH).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("failed to read {PACKAGES_LIST_PATH}: {e}"),
        )
    })?;
    Ok(parse_packages_list_all(&packages_list))
}

pub fn load_allowlist(root: &Path) -> Vec<RelayApp> {
    let path = root.join(RELAY_ALLOW_FILE);
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    if let Some(parent) = path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

pub fn allow_package(root: &Path, package_name: &str) -> io::Result<RelayApp> {
    if !valid_package_name(package_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid package name '{package_name}'"),
        ));
    }
    let packages_list = fs::read_to_string(PACKAGES_LIST_PATH).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("failed to read {PACKAGES_LIST_PATH}: {e}"),
        )
    })?;
    let app = find_package(&packages_list, package_name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("package '{package_name}' not found in {PACKAGES_LIST_PATH}"),
        )
    })?;

    let _guard = ALLOW_LOCK.lock().unwrap();
    let mut list = load_allowlist(root);
    if let Some(existing) = list.iter_mut().find(|a| a.package_name == package_name) {
        *existing = app.clone();
    } else {
        list.push(app.clone());
    }
    let json = serde_json::to_vec_pretty(&list).map_err(io::Error::other)?;
    write_atomic(&root.join(RELAY_ALLOW_FILE), &json)?;
    Ok(app)
}

pub fn revoke_package(root: &Path, package_name: &str) -> io::Result<bool> {
    if !valid_package_name(package_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid package name '{package_name}'"),
        ));
    }
    let _guard = ALLOW_LOCK.lock().unwrap();
    let mut list = load_allowlist(root);
    let before = list.len();
    list.retain(|a| a.package_name != package_name);
    if list.len() == before {
        return Ok(false);
    }
    let json = serde_json::to_vec_pretty(&list).map_err(io::Error::other)?;
    write_atomic(&root.join(RELAY_ALLOW_FILE), &json)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ssal-relay-allow-test-{nanos}"))
    }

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
            app.cli_socket,
            "/data/user/0/com.example.cam/cache/ssal-cli.sock"
        );
    }

    #[test]
    fn allow_and_revoke_round_trip_with_temp_file() {
        let root = temp_root();
        let app = relay_app_from_fields("com.example.mgr", 10500, "/data/user/0/com.example.mgr");
        let json = serde_json::to_vec_pretty(&vec![app.clone()]).unwrap();
        write_atomic(&root.join(RELAY_ALLOW_FILE), &json).unwrap();
        assert_eq!(load_allowlist(&root), vec![app]);
        assert!(revoke_package(&root, "com.example.mgr").unwrap());
        assert!(load_allowlist(&root).is_empty());
        assert!(!revoke_package(&root, "com.example.mgr").unwrap());
        let _ = fs::remove_dir_all(&root);
    }
}
