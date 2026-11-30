use ssal::relay::allowlist::{installed_identity, read_manager, valid_package_name, MANAGER_FILE};
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::Mutex;

const PACKAGE: &str = "alyac.android.ssalsurface";
static REGISTRATION: Mutex<()> = Mutex::new(());

pub(super) fn registration(
    root: &Path,
    action: Option<&str>,
    package: Option<&str>,
) -> io::Result<String> {
    let _guard = REGISTRATION.lock().unwrap();
    let path = root.join(MANAGER_FILE);
    match (action, package) {
        (Some("grant"), package) => {
            let package = package.unwrap_or(PACKAGE);
            if !valid_package_name(package) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid Host package name",
                ));
            }
            let (identity, _) = installed_identity(package)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{package} is not installed with an exclusive app UID for Host user 0"),
                )
            })?;
            super::atomic(&path, &serde_json::to_vec(&identity)?)?;
            Ok("registered".into())
        }
        (Some("revoke"), package) => {
            if let Some(package) = package {
                if !read_manager(root)?.is_some_and(|saved| saved.package_id == package) {
                    return Ok("unchanged".into());
                }
            }
            match fs::remove_file(&path) {
                Ok(()) => File::open(root)?.sync_all()?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            Ok("unregistered".into())
        }
        (Some(action @ ("status" | "selection")), None) => {
            let saved = read_manager(root)?;
            let state = match &saved {
                None => "unregistered",
                Some(saved)
                    if valid_package_name(&saved.package_id)
                        && !saved.signing_cert_sha256.is_empty()
                        && installed_identity(&saved.package_id)?
                            .is_some_and(|(installed, _)| installed == *saved) =>
                {
                    "registered"
                }
                Some(_) => "registration-stale",
            };
            if action == "status" {
                return Ok(state.into());
            }
            Ok(serde_json::json!({
                "state": state,
                "package_name": saved.map(|identity| identity.package_id),
            })
            .to_string())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected status, selection, grant [PACKAGE_NAME] or revoke [PACKAGE_NAME]",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ssal::relay::allowlist::AppIdentity;

    #[test]
    fn selection_replaces_the_manager_and_revokes_only_the_requested_package() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("ssal-manager-test-{}", std::process::id()));
        fs::create_dir(&root)?;
        let path = root.join(MANAGER_FILE);
        fs::create_dir(root.join("state"))?;
        fs::write(
            root.join("state/relay-allow.json"),
            br#"[{"package_name":"com.example.old"}]"#,
        )?;
        assert!(read_manager(&root)?.is_none());
        for package in ["com.example.old", "com.example.new"] {
            let identity = AppIdentity {
                package_id: package.into(),
                signing_cert_sha256: vec!["a".repeat(64)],
            };
            super::super::atomic(&path, &serde_json::to_vec(&identity)?)?;
        }
        assert_eq!(
            registration(&root, Some("revoke"), Some("com.example.old"))?,
            "unchanged"
        );
        assert_eq!(read_manager(&root)?.unwrap().package_id, "com.example.new");
        assert_eq!(
            registration(&root, Some("revoke"), Some("com.example.new"))?,
            "unregistered"
        );
        assert!(read_manager(&root)?.is_none());
        fs::remove_dir_all(root)
    }
}
