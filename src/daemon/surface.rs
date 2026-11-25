pub(crate) use super::presenter_relay::AllowedApp;
use super::presenter_relay::{self, RelayHandle};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::Command;

pub(super) const WORKER_ENV: &str = "SSAL_SURFACE_SESSION";
const RECEIVER: &str = "alyac.android.ssalsurface.GuestSessionReceiver";
const ACTION_PREFIX: &str = "alyac.android.ssalsurface.GUEST_SESSION_";

#[derive(Deserialize, Serialize)]
pub(crate) struct Session {
    pub(crate) app: AllowedApp,
    id: String,
}

impl Session {
    pub(super) fn start(relay: &RelayHandle, id: &str) -> io::Result<Option<Self>> {
        let allowed = presenter_relay::allowed_apps(relay);
        if allowed.is_empty() {
            return Ok(None);
        }
        let packages = fs::read_to_string("/data/system/packages.list")?;
        let mut failure = None;
        for app in allowed
            .iter()
            .filter_map(|entry| installed_app(entry, &packages))
        {
            let session = Self { app, id: id.into() };
            match session.send("START", None) {
                Ok(()) => return Ok(Some(session)),
                Err(error) => failure = Some(error),
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(None)
    }

    pub(crate) fn worker() -> Option<Self> {
        serde_json::from_str(&std::env::var(WORKER_ENV).ok()?).ok()
    }

    pub(crate) fn ready(&self) -> io::Result<()> {
        self.send("READY", Some(&File::open("/proc/1/ns/mnt")?))
    }

    pub(super) fn finish(&self, success: bool) -> io::Result<()> {
        self.send(if success { "STOP" } else { "FAILED" }, None)
    }

    fn command(&self, phase: &str) -> Command {
        let mut command = Command::new("/system/bin/cmd");
        command.args([
            "activity",
            "broadcast",
            "--user",
            "0",
            "-n",
            &format!("{}/{RECEIVER}", self.app.package_name),
            "-a",
            &format!("{ACTION_PREFIX}{phase}"),
            "--es",
            "session",
            &self.id,
        ]);
        command
    }

    fn send(&self, phase: &str, host_namespace: Option<&File>) -> io::Result<()> {
        let mut command = self.command(phase);
        if let Some(namespace) = host_namespace {
            let fd = namespace.as_raw_fd();
            unsafe {
                command.pre_exec(move || {
                    if libc::setns(fd, libc::CLONE_NEWNS) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let output = command.output()?;
        if !output.status.success() || !receiver_acknowledged(&output.stdout) {
            return Err(io::Error::other(format!(
                "{} {phase} failed ({}): {} {}",
                self.app.package_name,
                output.status,
                String::from_utf8_lossy(&output.stdout).trim(),
                String::from_utf8_lossy(&output.stderr).trim(),
            )));
        }
        Ok(())
    }
}

fn receiver_acknowledged(stdout: &[u8]) -> bool {
    String::from_utf8_lossy(stdout)
        .lines()
        .any(|line| line.trim() == "Broadcast completed: result=-1")
}

fn installed_app(allowed: &AllowedApp, packages: &str) -> Option<AllowedApp> {
    if !presenter_relay::valid_package_name(&allowed.package_name) {
        return None;
    }
    presenter_relay::parse_packages_list(packages, &allowed.package_name)
        .filter(|app| app.uid == allowed.uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_requires_the_uid_registered_by_allow() {
        let packages = "org.example.surface 10001 0 /data/user/0/org.example.surface\n";
        let mut allowed = AllowedApp {
            package_name: "org.example.surface".into(),
            uid: 10002,
            socket_path: String::new(),
        };
        assert!(installed_app(&allowed, packages).is_none());
        allowed.uid = 10001;
        assert_eq!(installed_app(&allowed, packages).unwrap().uid, 10001);
        allowed.package_name = "org.example.other".into();
        assert!(installed_app(&allowed, packages).is_none());
    }

    #[test]
    fn every_phase_notifies_the_allowed_receiver_without_starting_a_service() {
        let session = Session {
            app: AllowedApp {
                package_name: "org.example.surface".into(),
                uid: 10001,
                socket_path: String::new(),
            },
            id: "guest-test".into(),
        };
        for phase in ["START", "READY", "STOP", "FAILED"] {
            let command = session.command(phase);
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(args[1], "broadcast");
            assert_eq!(
                args[5],
                "org.example.surface/alyac.android.ssalsurface.GuestSessionReceiver"
            );
            assert_eq!(args[7], format!("{ACTION_PREFIX}{phase}").as_str());
            assert_eq!(args[10], "guest-test");
        }
    }

    #[test]
    fn successful_command_without_a_receiver_is_not_an_acknowledgment() {
        assert!(!receiver_acknowledged(b"Broadcast completed: result=0\n"));
        assert!(receiver_acknowledged(b"Broadcast completed: result=-1\n"));
    }
}
