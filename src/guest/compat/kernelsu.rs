//! Pre-arm KernelSU's one-shot `on_post_fs_data()` / `first_zygote` hook in Host context
//! before `ssal` enters the Guest mount namespace and runs `pivot_root`.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const APP_PROCESS_CANDIDATES: &[&str] = &[
    "system/bin/app_process64",
    "system/bin/app_process32",
    "system/bin/app_process",
];

const NOOP_BIN_CANDIDATES: &[&str] = &["system/bin/true", "system/bin/toybox"];

fn first_existing_in(root: &Path, relative_candidates: &[&str]) -> Option<PathBuf> {
    relative_candidates
        .iter()
        .map(|rel| root.join(rel))
        .find(|path| path.exists())
}

fn cpath(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)
}

/// Consumes KernelSU's one-shot `-Xzygote` hook in a short-lived private mount namespace
/// while `/data/system` still resolves to the Host inode.
///
/// Best-effort and non-fatal: on non-KernelSU kernels or hosts where `on_post_fs_data()`
/// already ran during boot, executing `toybox true -Xzygote` is a harmless no-op.
pub(crate) fn prearm_host_pkg_observer() {
    if !Path::new("/data/system").is_dir() {
        eprintln!("kernelsu host pre-arm: /data/system missing; skipping");
        return;
    }

    let host_root = Path::new("/");
    let Some(target) = first_existing_in(host_root, APP_PROCESS_CANDIDATES) else {
        eprintln!("kernelsu host pre-arm: no host app_process binary found; skipping");
        return;
    };
    let Some(noop_bin) = first_existing_in(host_root, NOOP_BIN_CANDIDATES) else {
        eprintln!("kernelsu host pre-arm: no host true/toybox binary found; skipping");
        return;
    };

    let (Ok(target_c), Ok(noop_c)) = (cpath(&target), cpath(&noop_bin)) else {
        eprintln!("kernelsu host pre-arm: invalid binary path; skipping");
        return;
    };

    let mut cmd = Command::new(&target);
    // Android's /system/bin/true is a symlink to toybox; pass argv[0]="true" so toybox
    // executes `true` (exit 0) while KernelSU matches filename "/system/bin/app_process*" and argv[1]="-Xzygote".
    cmd.arg0("true")
        .arg("-Xzygote")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    unsafe {
        cmd.pre_exec(move || {
            if libc::unshare(libc::CLONE_NEWNS) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::mount(
                std::ptr::null(),
                c"/".as_ptr(),
                std::ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                std::ptr::null(),
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            if libc::mount(
                noop_c.as_ptr(),
                target_c.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND,
                std::ptr::null(),
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }

    match cmd.output() {
        Ok(out) if out.status.success() => {
            println!(
                "kernelsu host pre-arm: {} -> {} ok",
                target.display(),
                noop_bin.display()
            );
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            eprintln!(
                "kernelsu host pre-arm: {} exited with {} ({})",
                target.display(),
                out.status,
                stderr.trim()
            );
        }
        Err(err) => {
            eprintln!(
                "kernelsu host pre-arm: failed to run {}: {err}",
                target.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ssal-ksu-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("system/bin")).unwrap();
        dir
    }

    #[test]
    fn prefers_app_process64_and_falls_back_to_32_or_generic() {
        let root = temp_root("app-process");
        assert_eq!(first_existing_in(&root, APP_PROCESS_CANDIDATES), None);

        let generic = root.join("system/bin/app_process");
        File::create(&generic).unwrap();
        assert_eq!(
            first_existing_in(&root, APP_PROCESS_CANDIDATES),
            Some(generic)
        );

        let p32 = root.join("system/bin/app_process32");
        File::create(&p32).unwrap();
        assert_eq!(first_existing_in(&root, APP_PROCESS_CANDIDATES), Some(p32));

        let p64 = root.join("system/bin/app_process64");
        File::create(&p64).unwrap();
        assert_eq!(first_existing_in(&root, APP_PROCESS_CANDIDATES), Some(p64));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prefers_true_and_falls_back_to_toybox() {
        let root = temp_root("noop-bin");
        assert_eq!(first_existing_in(&root, NOOP_BIN_CANDIDATES), None);

        let toybox = root.join("system/bin/toybox");
        File::create(&toybox).unwrap();
        assert_eq!(first_existing_in(&root, NOOP_BIN_CANDIDATES), Some(toybox));

        let true_bin = root.join("system/bin/true");
        File::create(&true_bin).unwrap();
        assert_eq!(
            first_existing_in(&root, NOOP_BIN_CANDIDATES),
            Some(true_bin)
        );

        let _ = fs::remove_dir_all(&root);
    }
}
