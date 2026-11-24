use crate::guest::init::Service;
use crate::guest::runtime::classpath::GuestClasspaths;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const PORTER_PACKAGE: &str = "eu.darken.porter";
const PORTER_SERVER_CLASS: &str = "eu.darken.porter.privileged.PorterServer";
const PORTER_PROCESS_NAME: &str = "porter_server";
const PORTER_SERVICE_NAME: &str = "porter";
const PORTER_POLL_INTERVAL: Duration = Duration::from_secs(5);
const PORTER_SHELL_CMD: &str = "exec /system/bin/app_process64 \"-Djava.class.path=$PORTER_APK_PATH\" \"-Dporter.library.path=$PORTER_LIB_DIR\" /system/bin --nice-name=porter_server eu.darken.porter.privileged.PorterServer";

pub(in crate::guest) fn enabled(start_system_server: bool) -> bool {
    start_system_server && !crate::guest::disabled("PORTER")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PorterApk {
    guest_apk_path: String,
    guest_lib_dir: String,
}

fn is_porter_package_dir(name: &str) -> bool {
    name == PORTER_PACKAGE || name.starts_with("eu.darken.porter-")
}

fn candidate_from_package_dir(data_app: &Path, pkg_dir: &Path) -> Option<(PorterApk, SystemTime)> {
    let apk_path = pkg_dir.join("base.apk");
    let meta = fs::metadata(&apk_path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let rel = apk_path.strip_prefix(data_app).ok()?;
    let rel_str = rel.to_str()?;
    let guest_apk_path = format!("/data/app/{rel_str}");
    let pkg_rel = pkg_dir.strip_prefix(data_app).ok()?.to_str()?;
    let guest_lib_dir = format!("/data/app/{pkg_rel}/lib/arm64");
    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    Some((
        PorterApk {
            guest_apk_path,
            guest_lib_dir,
        },
        modified,
    ))
}

fn find_porter_apk(root: &Path) -> Option<PorterApk> {
    let data_app = root.join("data/app");
    let entries = fs::read_dir(&data_app).ok()?;
    let mut best: Option<(PorterApk, SystemTime)> = None;

    let mut consider = |pkg_dir: PathBuf| {
        if let Some(candidate) = candidate_from_package_dir(&data_app, &pkg_dir) {
            if best.as_ref().is_none_or(|(_, t)| candidate.1 > *t) {
                best = Some(candidate);
            }
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if is_porter_package_dir(name_str) {
            consider(path);
        } else if name_str.starts_with("~~") {
            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if !sub_path.is_dir() {
                        continue;
                    }
                    if let Some(sub_name) = sub.file_name().to_str() {
                        if is_porter_package_dir(sub_name) {
                            consider(sub_path);
                        }
                    }
                }
            }
        }
    }

    best.map(|(apk, _)| apk)
}

fn build_env(apk: &PorterApk, classpaths: &GuestClasspaths) -> Vec<(&'static str, String)> {
    let mut env = vec![
        ("BOOTCLASSPATH", classpaths.boot.clone()),
        ("SYSTEMSERVERCLASSPATH", classpaths.system_server.clone()),
        ("CLASSPATH", apk.guest_apk_path.clone()),
        ("PORTER_APK_PATH", apk.guest_apk_path.clone()),
        ("PORTER_LIB_DIR", apk.guest_lib_dir.clone()),
        (
            "LD_LIBRARY_PATH",
            format!(
                "{}:/run/ssal:/apex/com.android.adbd/lib64:/system/lib64:/apex/com.android.os.statsd/lib64:/apex/com.android.i18n/lib64",
                apk.guest_lib_dir
            ),
        ),
    ];
    if let Some(classpath) = classpaths.dex2oat.as_deref() {
        env.push(("DEX2OATBOOTCLASSPATH", classpath.to_owned()));
    }
    env
}

pub(in crate::guest) struct PorterSupervisor {
    enabled: bool,
    service: Option<Service>,
    last_launched_apk: Option<String>,
    last_poll: Option<Instant>,
}

impl PorterSupervisor {
    pub(in crate::guest) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            service: None,
            last_launched_apk: None,
            last_poll: None,
        }
    }

    pub(in crate::guest) fn tick(
        &mut self,
        root: &Path,
        classpaths: &GuestClasspaths,
        boot_completed: bool,
    ) {
        if !self.enabled {
            return;
        }
        if let Some(service) = self.service.as_mut() {
            let _ = service.drain_output();
            if service.exited().unwrap_or(false) {
                let status = service.exit_status().ok().flatten();
                let log = fs::read_to_string(&service.log).unwrap_or_default();
                eprintln!(
                    "GUEST_PORTER=EXITED status={status:?} apk={:?} log={log:?}",
                    self.last_launched_apk
                );
                self.service = None;
            }
        }
        if !boot_completed {
            return;
        }
        if self
            .last_poll
            .is_some_and(|t| t.elapsed() < PORTER_POLL_INTERVAL)
        {
            return;
        }
        self.last_poll = Some(Instant::now());

        let _ = (PORTER_SERVER_CLASS, PORTER_PROCESS_NAME);

        match find_porter_apk(root) {
            Some(apk) => {
                if self.service.is_some()
                    && self.last_launched_apk.as_deref() == Some(apk.guest_apk_path.as_str())
                {
                    return;
                }
                if let Some(mut old) = self.service.take() {
                    let _ = old.stop();
                }
                if self.last_launched_apk.as_deref() == Some(apk.guest_apk_path.as_str()) {
                    return;
                }
                let env_owned = build_env(&apk, classpaths);
                let env_refs: Vec<(&str, &str)> =
                    env_owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
                match Service::start(
                    root,
                    "/system/bin/sh",
                    &["-c", PORTER_SHELL_CMD],
                    PORTER_SERVICE_NAME,
                    2000,
                    None,
                    &env_refs,
                ) {
                    Ok(svc) => {
                        println!(
                            "GUEST_PORTER=STARTED pid={} uid=2000 apk={}",
                            svc.pid(),
                            apk.guest_apk_path
                        );
                        self.service = Some(svc);
                        self.last_launched_apk = Some(apk.guest_apk_path);
                    }
                    Err(err) => {
                        eprintln!(
                            "GUEST_PORTER=START_FAILED apk={} err={err}",
                            apk.guest_apk_path
                        );
                        self.last_launched_apk = Some(apk.guest_apk_path);
                    }
                }
            }
            None => {
                if let Some(mut old) = self.service.take() {
                    let _ = old.stop();
                    println!("GUEST_PORTER=STOPPED reason=uninstalled");
                }
                self.last_launched_apk = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ssal-porter-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_android11_porter_apk() {
        let root = temp_root("a11");
        let pkg = root.join("data/app/~~abc123/eu.darken.porter-xyz789");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("base.apk"), b"apk").unwrap();

        let found = find_porter_apk(&root).unwrap();
        assert_eq!(
            found.guest_apk_path,
            "/data/app/~~abc123/eu.darken.porter-xyz789/base.apk"
        );
        assert_eq!(
            found.guest_lib_dir,
            "/data/app/~~abc123/eu.darken.porter-xyz789/lib/arm64"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_legacy_porter_apk() {
        let root = temp_root("legacy");
        let pkg = root.join("data/app/eu.darken.porter-1");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("base.apk"), b"apk").unwrap();

        let found = find_porter_apk(&root).unwrap();
        assert_eq!(found.guest_apk_path, "/data/app/eu.darken.porter-1/base.apk");
        assert_eq!(
            found.guest_lib_dir,
            "/data/app/eu.darken.porter-1/lib/arm64"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_compat_and_unrelated_packages() {
        let root = temp_root("ignore");
        for rel in [
            "data/app/~~aaa/eu.darken.porter.compat-1",
            "data/app/eu.darken.porter.compat-2",
            "data/app/~~bbb/com.example.other-1",
        ] {
            let dir = root.join(rel);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("base.apk"), b"apk").unwrap();
        }
        assert_eq!(find_porter_apk(&root), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn build_env_sets_expected_vars() {
        let apk = PorterApk {
            guest_apk_path: "/data/app/~~abc/eu.darken.porter-xyz/base.apk".into(),
            guest_lib_dir: "/data/app/~~abc/eu.darken.porter-xyz/lib/arm64".into(),
        };
        let classpaths = GuestClasspaths {
            boot: "/system/framework/core.jar".into(),
            dex2oat: Some("/system/framework/oat.jar".into()),
            system_server: "/system/framework/services.jar".into(),
            standalone_system_server: None,
        };
        let env = build_env(&apk, &classpaths);
        let find = |k: &str| env.iter().find(|(ek, _)| *ek == k).map(|(_, v)| v.as_str());

        assert_eq!(find("CLASSPATH"), Some(apk.guest_apk_path.as_str()));
        assert_eq!(find("PORTER_APK_PATH"), Some(apk.guest_apk_path.as_str()));
        assert_eq!(find("PORTER_LIB_DIR"), Some(apk.guest_lib_dir.as_str()));
        assert!(find("LD_LIBRARY_PATH")
            .unwrap()
            .starts_with(&apk.guest_lib_dir));
        assert_eq!(find("BOOTCLASSPATH"), Some("/system/framework/core.jar"));
        assert_eq!(
            find("SYSTEMSERVERCLASSPATH"),
            Some("/system/framework/services.jar")
        );
        assert_eq!(
            find("DEX2OATBOOTCLASSPATH"),
            Some("/system/framework/oat.jar")
        );
    }
}
