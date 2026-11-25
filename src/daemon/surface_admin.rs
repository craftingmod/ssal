use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;

const PACKAGE: &str = "alyac.android.ssalsurface";
static REGISTRATION: Mutex<()> = Mutex::new(());

#[derive(Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct AppIdentity {
    package_id: String,
    signing_cert_sha256: Vec<String>,
}

fn parse_signers(output: &str) -> io::Result<Option<AppIdentity>> {
    if output.trim() == "missing" {
        return Ok(None);
    }
    let mut certs: Vec<_> = output.lines().map(str::to_owned).collect();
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
    Ok(Some(AppIdentity {
        package_id: PACKAGE.into(),
        signing_cert_sha256: certs,
    }))
}

fn installed_identity() -> io::Result<Option<AppIdentity>> {
    let jar = std::env::current_exe()?.with_file_name("surface-signers.jar");
    let output = Command::new("/system/bin/app_process64")
        .env("CLASSPATH", jar)
        .args(["/system/bin", "dev.ssal.surface.SurfaceSigners", PACKAGE])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "Host Package Manager ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    parse_signers(std::str::from_utf8(&output.stdout).map_err(io::Error::other)?)
}

pub(super) fn registration(root: &Path, action: Option<&str>) -> io::Result<&'static str> {
    let _guard = REGISTRATION.lock().unwrap();
    let path = root.join("surface-admin.json");
    match action {
        Some("grant") => {
            let identity = installed_identity()?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "SsalSurface is not installed for Host user 0",
                )
            })?;
            super::atomic(&path, &serde_json::to_vec(&identity)?)?;
            Ok("registered")
        }
        Some("revoke") => {
            match fs::remove_file(&path) {
                Ok(()) => File::open(root)?.sync_all()?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            Ok("unregistered")
        }
        Some("status") => {
            let saved = match fs::read(&path) {
                Ok(bytes) => serde_json::from_slice::<AppIdentity>(&bytes)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok("unregistered"),
                Err(error) => return Err(error),
            };
            if saved.package_id != PACKAGE || saved.signing_cert_sha256.is_empty() {
                return Ok("registration-stale");
            }
            Ok(if installed_identity()?.as_ref() == Some(&saved) {
                "registered"
            } else {
                "registration-stale"
            })
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected status, grant or revoke",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_matches_the_exact_signer_set_regardless_of_order() {
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let saved = parse_signers(&format!("{first}\n{second}\n")).unwrap();
        assert!(saved == parse_signers(&format!("{second}\n{first}\n")).unwrap());
        assert!(saved != parse_signers(&first).unwrap());
        assert!(parse_signers("missing\n").unwrap().is_none());
        assert!(parse_signers("").is_err());
        assert!(parse_signers("untrusted output").is_err());
    }
}
