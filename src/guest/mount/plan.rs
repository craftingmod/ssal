//! Compiled mount plan schema and static invariant validator.
use super::profile::relative;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;

pub(in crate::guest) const VERSION: u32 = 1;

const ALLOWED_HOST_SOURCES: &[&str] = &[
    "vendor",
    "odm",
    "vendor_dlkm",
    "sys/fs/selinux",
    "sys/fs/selinux/context",
];

const FORBIDDEN_HOST_PREFIXES: &[&str] = &[
    "data",
    "metadata",
    "config",
    "dev",
    "proc",
    "sys/fs/cgroup",
    "sys/fs/bpf",
];

const FORBIDDEN_SECURITY_TOKENS: &[&str] = &[
    "gatekeeper",
    "weaver",
    "keymint",
    "keymaster",
    "qseecom",
    "trusty",
    "keystore",
    "tee",
];

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct DirSpec {
    pub path: String,
    pub mode: u32,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct TmpfsMountSpec {
    pub path: String,
    pub mode: u32,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub readonly: bool,
    #[serde(default)]
    pub children: Vec<TmpfsMountSpec>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct SpecialFsSpec {
    pub source: String,
    pub target: String,
    pub fstype: String,
    pub flags: Vec<String>,
    pub options: String,
}

impl SpecialFsSpec {
    pub(in crate::guest) fn mount_flags(&self) -> io::Result<libc::c_ulong> {
        let mut out: libc::c_ulong = 0;
        for flag in &self.flags {
            match flag.as_str() {
                "ro" => out |= libc::MS_RDONLY,
                "nosuid" => out |= libc::MS_NOSUID,
                "nodev" => out |= libc::MS_NODEV,
                "noexec" => out |= libc::MS_NOEXEC,
                other => {
                    return Err(io::Error::other(format!(
                        "unsupported special_fs mount flag '{other}' for {}",
                        self.target
                    )));
                }
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct HostBindSpec {
    pub host_source: String,
    pub guest_target: String,
    pub readonly: bool,
    pub optional: bool,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct GuestBindSpec {
    pub source: String,
    pub target: String,
    pub source_mode: Option<u32>,
    pub target_mode: Option<u32>,
    pub readonly: bool,
    pub verify_same_dir: bool,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct SymlinkSpec {
    pub link_path: String,
    pub target: String,
    pub if_absent: bool,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct SameDirCheck {
    pub left: String,
    pub right: String,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::guest) struct MountPlan {
    pub version: u32,
    pub profile_name: String,
    pub profile_version: u32,
    pub mode: String,
    pub hwbinder: bool,
    pub has_policy: bool,
    pub base_dirs: Vec<DirSpec>,
    pub tmpfs_mounts: Vec<TmpfsMountSpec>,
    pub special_fs: Vec<SpecialFsSpec>,
    pub host_binds: Vec<HostBindSpec>,
    pub storage_dirs: Vec<DirSpec>,
    pub data_dirs: Vec<DirSpec>,
    pub guest_binds: Vec<GuestBindSpec>,
    pub symlinks: Vec<SymlinkSpec>,
    pub same_dir_checks: Vec<SameDirCheck>,
}

fn validate_guest_path(path: &str, label: &str) -> io::Result<()> {
    if path.starts_with('/') || path.ends_with('/') || path.contains("//") || !relative(path) {
        return Err(io::Error::other(format!(
            "invalid guest relative path for {label}: '{path}'"
        )));
    }
    Ok(())
}

fn validate_mode(mode: u32, path: &str) -> io::Result<()> {
    if mode > 0o7777 {
        return Err(io::Error::other(format!(
            "invalid mode {mode:#o} for '{path}'"
        )));
    }
    Ok(())
}

fn validate_host_source(host_source: &str) -> io::Result<()> {
    if !host_source.starts_with('/')
        || host_source.ends_with('/')
        || host_source.contains("//")
        || host_source.split('/').any(|part| part == "..")
    {
        return Err(io::Error::other(format!(
            "invalid host bind source path: '{host_source}'"
        )));
    }
    let normalized = &host_source[1..];
    if normalized.is_empty() {
        return Err(io::Error::other("host bind source '/' is forbidden"));
    }
    let lower = normalized.to_ascii_lowercase();
    if let Some(token) = FORBIDDEN_SECURITY_TOKENS
        .iter()
        .find(|token| lower.contains(**token))
    {
        return Err(io::Error::other(format!(
            "forbidden host security path '{host_source}' (matched '{token}')"
        )));
    }
    if FORBIDDEN_HOST_PREFIXES
        .iter()
        .any(|prefix| normalized == *prefix || normalized.starts_with(&format!("{prefix}/")))
    {
        return Err(io::Error::other(format!(
            "forbidden host bind prefix: '{host_source}'"
        )));
    }
    if !ALLOWED_HOST_SOURCES.contains(&normalized) {
        return Err(io::Error::other(format!(
            "host bind source '{host_source}' is not in the allowlist"
        )));
    }
    Ok(())
}

fn check_and_record_mount(
    mounted: &mut Vec<String>,
    ro_tmpfs: &[String],
    target: &str,
) -> io::Result<()> {
    if mounted.iter().any(|existing| existing == target) {
        return Err(io::Error::other(format!(
            "duplicate mount target: '{target}'"
        )));
    }
    let prefix = format!("{target}/");
    if let Some(child) = mounted.iter().find(|existing| existing.starts_with(&prefix)) {
        return Err(io::Error::other(format!(
            "mount '{target}' shadows already-mounted child '{child}'"
        )));
    }
    if let Some(ro_parent) = ro_tmpfs
        .iter()
        .find(|ro| target == ro.as_str() || target.starts_with(&format!("{ro}/")))
    {
        return Err(io::Error::other(format!(
            "cannot mount '{target}' under sealed read-only tmpfs '{ro_parent}'"
        )));
    }
    mounted.push(target.to_owned());
    Ok(())
}

fn validate_tmpfs_recursive(
    spec: &TmpfsMountSpec,
    mounted: &mut Vec<String>,
    tmpfs_targets: &mut Vec<String>,
    ro_tmpfs: &mut Vec<String>,
) -> io::Result<()> {
    validate_guest_path(&spec.path, "tmpfs_mounts")?;
    validate_mode(spec.mode, &spec.path)?;
    check_and_record_mount(mounted, ro_tmpfs, &spec.path)?;
    tmpfs_targets.push(spec.path.clone());

    let parent_prefix = format!("{}/", spec.path);
    for child in &spec.children {
        validate_guest_path(&child.path, "tmpfs_mounts.children")?;
        if !child.path.starts_with(&parent_prefix) {
            return Err(io::Error::other(format!(
                "tmpfs child '{}' is not a descendant of '{}'",
                child.path, spec.path
            )));
        }
        validate_tmpfs_recursive(child, mounted, tmpfs_targets, ro_tmpfs)?;
    }
    if spec.readonly {
        ro_tmpfs.push(spec.path.clone());
    }
    Ok(())
}

impl MountPlan {
    /// Validate mount ordering, security boundaries, and CE/DE layout invariants.
    pub(in crate::guest) fn validate(&self) -> io::Result<()> {
        if self.version != VERSION {
            return Err(io::Error::other(format!(
                "unsupported mount plan version: expected {VERSION}, got {}",
                self.version
            )));
        }

        for dir in &self.base_dirs {
            validate_guest_path(&dir.path, "base_dirs")?;
            validate_mode(dir.mode, &dir.path)?;
        }

        let mut mounted = Vec::new();
        let mut tmpfs_targets = Vec::new();
        let mut ro_tmpfs = Vec::new();

        for spec in &self.tmpfs_mounts {
            validate_tmpfs_recursive(spec, &mut mounted, &mut tmpfs_targets, &mut ro_tmpfs)?;
        }

        for spec in &self.special_fs {
            validate_guest_path(&spec.target, "special_fs.target")?;
            spec.mount_flags()?;
            check_and_record_mount(&mut mounted, &ro_tmpfs, &spec.target)?;
        }

        for bind in &self.host_binds {
            validate_host_source(&bind.host_source)?;
            validate_guest_path(&bind.guest_target, "host_binds.guest_target")?;
            check_and_record_mount(&mut mounted, &ro_tmpfs, &bind.guest_target)?;
        }

        for dir in &self.storage_dirs {
            validate_guest_path(&dir.path, "storage_dirs")?;
            validate_mode(dir.mode, &dir.path)?;
        }

        for dir in &self.data_dirs {
            validate_guest_path(&dir.path, "data_dirs")?;
            validate_mode(dir.mode, &dir.path)?;
            if dir.path == "data/user/0" || dir.path == "user/0" {
                return Err(io::Error::other(format!(
                    "data_dirs must not create '{}' as a directory; /data/user/0 must remain a symlink",
                    dir.path
                )));
            }
        }

        for bind in &self.guest_binds {
            validate_guest_path(&bind.source, "guest_binds.source")?;
            validate_guest_path(&bind.target, "guest_binds.target")?;
            if let Some(mode) = bind.source_mode {
                validate_mode(mode, &bind.source)?;
            }
            if let Some(mode) = bind.target_mode {
                validate_mode(mode, &bind.target)?;
            }
            if bind.source == "data/user/0" {
                return Err(io::Error::other(
                    "guest_binds source must not be 'data/user/0'; use 'data/data'",
                ));
            }
            if !tmpfs_targets
                .iter()
                .any(|tmpfs| bind.target.starts_with(&format!("{tmpfs}/")))
            {
                return Err(io::Error::other(format!(
                    "guest_binds target '{}' must reside under a mounted tmpfs",
                    bind.target
                )));
            }
            check_and_record_mount(&mut mounted, &ro_tmpfs, &bind.target)?;
        }

        let mut seen_links = BTreeSet::new();
        for link in &self.symlinks {
            validate_guest_path(&link.link_path, "symlinks.link_path")?;
            if link.target.is_empty() {
                return Err(io::Error::other(format!(
                    "symlink '{}' has empty target",
                    link.link_path
                )));
            }
            if !seen_links.insert(link.link_path.as_str()) {
                return Err(io::Error::other(format!(
                    "duplicate symlink path: '{}'",
                    link.link_path
                )));
            }
            if mounted.iter().any(|target| target == &link.link_path) {
                return Err(io::Error::other(format!(
                    "symlink '{}' collides with a mount target",
                    link.link_path
                )));
            }
        }

        for check in &self.same_dir_checks {
            validate_guest_path(&check.left, "same_dir_checks.left")?;
            validate_guest_path(&check.right, "same_dir_checks.right")?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_plan() -> MountPlan {
        MountPlan {
            version: VERSION,
            profile_name: "test".to_owned(),
            profile_version: 1,
            mode: "--prepare-worker".to_owned(),
            hwbinder: false,
            has_policy: true,
            base_dirs: vec![DirSpec {
                path: "data".to_owned(),
                mode: 0o755,
                uid: None,
                gid: None,
            }],
            tmpfs_mounts: vec![
                TmpfsMountSpec {
                    path: "mnt".to_owned(),
                    mode: 0o755,
                    uid: None,
                    gid: None,
                    readonly: false,
                    children: vec![],
                },
                TmpfsMountSpec {
                    path: "metadata".to_owned(),
                    mode: 0o755,
                    uid: Some(0),
                    gid: Some(0),
                    readonly: true,
                    children: vec![TmpfsMountSpec {
                        path: "metadata/aconfig".to_owned(),
                        mode: 0o775,
                        uid: Some(0),
                        gid: Some(1000),
                        readonly: false,
                        children: vec![],
                    }],
                },
            ],
            special_fs: vec![SpecialFsSpec {
                source: "proc".to_owned(),
                target: "proc".to_owned(),
                fstype: "proc".to_owned(),
                flags: vec![
                    "nosuid".to_owned(),
                    "nodev".to_owned(),
                    "noexec".to_owned(),
                ],
                options: "hidepid=2".to_owned(),
            }],
            host_binds: vec![HostBindSpec {
                host_source: "/vendor".to_owned(),
                guest_target: "vendor".to_owned(),
                readonly: true,
                optional: true,
            }],
            storage_dirs: vec![],
            data_dirs: vec![DirSpec {
                path: "data/media".to_owned(),
                mode: 0o2770,
                uid: Some(1023),
                gid: Some(1015),
            }],
            guest_binds: vec![GuestBindSpec {
                source: "data/media".to_owned(),
                target: "mnt/pass_through/0/emulated".to_owned(),
                source_mode: None,
                target_mode: None,
                readonly: false,
                verify_same_dir: false,
            }],
            symlinks: vec![SymlinkSpec {
                link_path: "sdcard".to_owned(),
                target: "/storage/self/primary".to_owned(),
                if_absent: true,
            }],
            same_dir_checks: vec![SameDirCheck {
                left: "data/media/0".to_owned(),
                right: "storage/self/primary".to_owned(),
            }],
        }
    }

    #[test]
    fn validates_minimal_plan() -> io::Result<()> {
        minimal_plan().validate()
    }

    #[test]
    fn rejects_mount_shadowing_parent_after_child() {
        let mut plan = minimal_plan();
        plan.tmpfs_mounts = vec![
            TmpfsMountSpec {
                path: "mnt/runtime".to_owned(),
                mode: 0o755,
                uid: None,
                gid: None,
                readonly: false,
                children: vec![],
            },
            TmpfsMountSpec {
                path: "mnt".to_owned(),
                mode: 0o755,
                uid: None,
                gid: None,
                readonly: false,
                children: vec![],
            },
        ];
        let err = plan.validate().unwrap_err();
        assert!(err.to_string().contains("shadows"), "{err}");
    }

    #[test]
    fn rejects_duplicate_mount_target() {
        let mut plan = minimal_plan();
        plan.tmpfs_mounts.push(TmpfsMountSpec {
            path: "mnt".to_owned(),
            mode: 0o755,
            uid: None,
            gid: None,
            readonly: false,
            children: vec![],
        });
        let err = plan.validate().unwrap_err();
        assert!(err.to_string().contains("duplicate mount target"), "{err}");
    }

    #[test]
    fn rejects_mount_under_sealed_readonly_tmpfs() {
        let mut plan = minimal_plan();
        plan.guest_binds.push(GuestBindSpec {
            source: "data/media".to_owned(),
            target: "metadata/extra".to_owned(),
            source_mode: None,
            target_mode: None,
            readonly: false,
            verify_same_dir: false,
        });
        let err = plan.validate().unwrap_err();
        assert!(err.to_string().contains("sealed read-only tmpfs"), "{err}");
    }

    #[test]
    fn rejects_forbidden_host_bind_paths() {
        for forbidden in [
            "/data",
            "/dev/qseecom",
            "/vendor/bin/hw/gatekeeper",
            "/metadata",
            "/sys/fs/bpf",
            "/vendor/../data",
        ] {
            let mut plan = minimal_plan();
            plan.host_binds.push(HostBindSpec {
                host_source: forbidden.to_owned(),
                guest_target: "vendor".to_owned(),
                readonly: true,
                optional: false,
            });
            assert!(
                plan.validate().is_err(),
                "expected host bind '{forbidden}' to be rejected"
            );
        }
    }

    #[test]
    fn rejects_path_traversal_and_slashes() {
        for bad in ["/data", "data/", "data//media", "../etc", ""] {
            let mut plan = minimal_plan();
            plan.base_dirs[0].path = bad.to_owned();
            assert!(
                plan.validate().is_err(),
                "expected path '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn rejects_data_user_0_dir_and_bind_source() {
        let mut plan = minimal_plan();
        plan.data_dirs.push(DirSpec {
            path: "data/user/0".to_owned(),
            mode: 0o771,
            uid: Some(1000),
            gid: Some(1000),
        });
        assert!(plan.validate().is_err());

        let mut plan = minimal_plan();
        plan.guest_binds[0].source = "data/user/0".to_owned();
        assert!(plan.validate().is_err());
    }

    #[test]
    fn rejects_symlink_colliding_with_mount_target() {
        let mut plan = minimal_plan();
        plan.symlinks.push(SymlinkSpec {
            link_path: "mnt".to_owned(),
            target: "/data/media".to_owned(),
            if_absent: false,
        });
        let err = plan.validate().unwrap_err();
        assert!(err.to_string().contains("collides"), "{err}");
    }
}
