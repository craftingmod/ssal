//! Mount plan compiler and `mount/plan.json` persistence.
use super::plan::{
    DirSpec, GuestBindSpec, HostBindSpec, MountPlan, SameDirCheck, SpecialFsSpec, SymlinkSpec,
    TmpfsMountSpec, VERSION,
};
use super::profile::Profile;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(in crate::guest) struct CompileInput<'a> {
    pub profile: &'a Profile,
    pub mode: &'a str,
    pub hwbinder: bool,
    pub has_policy: bool,
}

const BASE_DIRS: &[&str] = &[
    "data",
    "dev",
    "proc",
    "sys",
    "vendor",
    "odm",
    "vendor_dlkm",
];

const STORAGE_OWNED_DIRS: &[(&str, u32, u32, u32)] = &[
    ("mnt/user", 0o755, 0, 0),
    ("mnt/user/0", 0o755, 0, 0),
    ("mnt/user/0/self", 0o755, 0, 0),
    ("mnt/installer", 0o755, 0, 0),
    ("mnt/androidwritable", 0o755, 0, 0),
    ("mnt/pass_through", 0o700, 0, 0),
    ("mnt/pass_through/0", 0o710, 0, 1023),
    ("mnt/pass_through/0/self", 0o710, 0, 1023),
    ("mnt/pass_through/0/emulated", 0o710, 0, 1023),
    ("mnt/pass_through/0/emulated/0", 0o710, 0, 1023),
    ("mnt/appfuse", 0o711, 0, 0),
    ("mnt/media_rw", 0o750, 0, 1023),
    ("mnt/expand", 0o771, 1000, 1000),
    ("mnt/secure", 0o700, 0, 0),
    ("mnt/secure/asec", 0o700, 0, 0),
    ("mnt/asec", 0o755, 0, 1000),
    ("mnt/obb", 0o755, 0, 1000),
    ("mnt/runtime", 0o700, 0, 0),
];

const RUNTIME_VIEWS: &[&str] = &["default", "read", "write", "full"];

const DATA_OWNED_DIRS: &[(&str, u32, u32, u32)] = &[
    ("data/media", 0o2770, 1023, 1015),
    ("data/media/0", 0o2770, 1023, 1015),
    ("data/anr", 0o775, 1000, 1000),
    ("data/misc", 0o1771, 1000, 9998),
    ("data/misc/apexdata", 0o711, 0, 0),
    ("data/misc/apexdata/com.android.permission", 0o700, 1000, 1000),
    ("data/misc/apexdata/com.android.tethering", 0o771, 1000, 1000),
    (
        "data/misc/apexdata/com.android.tethering/netstats",
        0o771,
        1000,
        1000,
    ),
    ("data/misc/apexdata/com.android.wifi", 0o770, 1000, 1000),
    ("data/misc/critical-events", 0o771, 1000, 1000),
    ("data/misc/wifi", 0o770, 1000, 1000),
    ("data/misc_ce", 0o1771, 1000, 9998),
    ("data/misc_ce/0", 0o1771, 1000, 9998),
    ("data/misc_ce/0/apexdata", 0o711, 0, 0),
    ("data/misc_ce/0/apexdata/com.android.wifi", 0o770, 1000, 1000),
    ("data/misc_de", 0o1771, 1000, 9998),
    ("data/misc_de/0", 0o1771, 1000, 9998),
    ("data/misc_de/0/apexdata", 0o711, 0, 0),
    (
        "data/misc_de/0/apexdata/com.android.permission",
        0o700,
        1000,
        1000,
    ),
    ("data/misc_de/0/apexdata/com.android.wifi", 0o770, 1000, 1000),
    ("data/system", 0o775, 1000, 1000),
    ("data/system/dropbox", 0o700, 1000, 1000),
    ("data/system/users", 0o775, 1000, 1000),
    ("data/system/users/0", 0o775, 1000, 1000),
    ("data/system_ce", 0o770, 1000, 1000),
    ("data/system_ce/0", 0o770, 1000, 1000),
    ("data/system_de", 0o770, 1000, 1000),
    ("data/system_de/0", 0o770, 1000, 1000),
    ("data/user", 0o711, 1000, 1000),
    ("data/user_de", 0o711, 1000, 1000),
    ("data/user_de/0", 0o711, 1000, 1000),
];

const DATA_MIRROR_BINDS: &[(&str, &str)] = &[
    ("data/user_de/0", "data_mirror/data_de/null/0"),
    ("data/data", "data_mirror/data_ce/null/0"),
    ("data/misc/profiles/cur", "data_mirror/cur_profiles"),
    ("data/misc/profiles/ref", "data_mirror/ref_profiles"),
];

pub(in crate::guest) fn compile(input: &CompileInput<'_>) -> io::Result<MountPlan> {
    let base_dirs = BASE_DIRS
        .iter()
        .map(|path| DirSpec {
            path: (*path).to_owned(),
            mode: 0o755,
            uid: None,
            gid: None,
        })
        .collect();

    let mut tmpfs_mounts: Vec<TmpfsMountSpec> = input
        .profile
        .tmpfs
        .iter()
        .map(|path| TmpfsMountSpec {
            path: path.clone(),
            mode: 0o755,
            uid: None,
            gid: None,
            readonly: false,
            children: Vec::new(),
        })
        .collect();

    for entry in &input.profile.runtime_tmpfs {
        let mode = u32::from_str_radix(&entry.mode, 8).map_err(io::Error::other)?;
        let children = if entry.path == "metadata" {
            vec![TmpfsMountSpec {
                path: "metadata/aconfig".to_owned(),
                mode: 0o775,
                uid: Some(0),
                gid: Some(1000),
                readonly: false,
                children: Vec::new(),
            }]
        } else {
            Vec::new()
        };
        tmpfs_mounts.push(TmpfsMountSpec {
            path: entry.path.clone(),
            mode,
            uid: Some(entry.uid),
            gid: Some(entry.gid),
            readonly: entry.readonly,
            children,
        });
    }

    let special_fs = vec![
        SpecialFsSpec {
            source: "proc".to_owned(),
            target: "proc".to_owned(),
            fstype: "proc".to_owned(),
            flags: vec![
                "nosuid".to_owned(),
                "nodev".to_owned(),
                "noexec".to_owned(),
            ],
            options: "hidepid=2".to_owned(),
        },
        SpecialFsSpec {
            source: "sysfs".to_owned(),
            target: "sys".to_owned(),
            fstype: "sysfs".to_owned(),
            flags: vec![
                "ro".to_owned(),
                "nosuid".to_owned(),
                "nodev".to_owned(),
                "noexec".to_owned(),
            ],
            options: String::new(),
        },
    ];

    let mut host_binds = Vec::new();
    if !input.hwbinder {
        for path in &input.profile.host_readonly {
            host_binds.push(HostBindSpec {
                host_source: format!("/{path}"),
                guest_target: path.clone(),
                readonly: true,
                optional: true,
            });
        }
    }
    for entry in &input.profile.host_runtime {
        host_binds.push(HostBindSpec {
            host_source: format!("/{}", entry.path),
            guest_target: entry.path.clone(),
            readonly: entry.readonly,
            optional: true,
        });
    }
    if input.has_policy {
        host_binds.push(HostBindSpec {
            host_source: "/sys/fs/selinux/context".to_owned(),
            guest_target: "sys/fs/selinux/context".to_owned(),
            readonly: false,
            optional: false,
        });
    }

    let mut storage_dirs: Vec<DirSpec> = STORAGE_OWNED_DIRS
        .iter()
        .map(|(path, mode, uid, gid)| DirSpec {
            path: (*path).to_owned(),
            mode: *mode,
            uid: Some(*uid),
            gid: Some(*gid),
        })
        .collect();
    for view in RUNTIME_VIEWS {
        storage_dirs.push(DirSpec {
            path: format!("mnt/runtime/{view}/self"),
            mode: 0o755,
            uid: None,
            gid: None,
        });
    }

    let data_dirs = DATA_OWNED_DIRS
        .iter()
        .map(|(path, mode, uid, gid)| DirSpec {
            path: (*path).to_owned(),
            mode: *mode,
            uid: Some(*uid),
            gid: Some(*gid),
        })
        .collect();

    let mut guest_binds: Vec<GuestBindSpec> = DATA_MIRROR_BINDS
        .iter()
        .map(|(source, target)| GuestBindSpec {
            source: (*source).to_owned(),
            target: (*target).to_owned(),
            source_mode: Some(0o711),
            target_mode: Some(0o711),
            readonly: false,
            verify_same_dir: false,
        })
        .collect();
    for target in &input.profile.media_views {
        guest_binds.push(GuestBindSpec {
            source: "data/media".to_owned(),
            target: target.clone(),
            source_mode: None,
            target_mode: Some(0o755),
            readonly: false,
            verify_same_dir: true,
        });
    }
    guest_binds.push(GuestBindSpec {
        source: "data/media".to_owned(),
        target: "mnt/pass_through/0/emulated".to_owned(),
        source_mode: None,
        target_mode: None,
        readonly: false,
        verify_same_dir: false,
    });

    let mut symlinks: Vec<SymlinkSpec> = RUNTIME_VIEWS
        .iter()
        .map(|view| SymlinkSpec {
            link_path: format!("mnt/runtime/{view}/self/primary"),
            target: "/mnt/user/0/primary".to_owned(),
            if_absent: false,
        })
        .collect();
    symlinks.extend([
        SymlinkSpec {
            link_path: "mnt/user/0/self/primary".to_owned(),
            target: "../emulated/0".to_owned(),
            if_absent: false,
        },
        SymlinkSpec {
            link_path: "mnt/user/0/primary".to_owned(),
            target: "emulated/0".to_owned(),
            if_absent: false,
        },
        SymlinkSpec {
            link_path: "storage/self".to_owned(),
            target: "/mnt/user/0/self".to_owned(),
            if_absent: false,
        },
        SymlinkSpec {
            link_path: "mnt/sdcard".to_owned(),
            target: "/storage/self/primary".to_owned(),
            if_absent: false,
        },
        SymlinkSpec {
            link_path: "sdcard".to_owned(),
            target: "/storage/self/primary".to_owned(),
            if_absent: true,
        },
    ]);

    let plan = MountPlan {
        version: VERSION,
        profile_name: input.profile.name.clone(),
        profile_version: input.profile.version,
        mode: input.mode.to_owned(),
        hwbinder: input.hwbinder,
        has_policy: input.has_policy,
        base_dirs,
        tmpfs_mounts,
        special_fs,
        host_binds,
        storage_dirs,
        data_dirs,
        guest_binds,
        symlinks,
        same_dir_checks: vec![SameDirCheck {
            left: "data/media/0".to_owned(),
            right: "storage/self/primary".to_owned(),
        }],
    };
    plan.validate()?;
    Ok(plan)
}

pub(in crate::guest) fn write_plan(profile_dir: &Path, plan: &MountPlan) -> io::Result<PathBuf> {
    let dir = profile_dir.join("mount");
    fs::create_dir_all(&dir)?;
    let path = dir.join("plan.json");
    let json = serde_json::to_string_pretty(plan)
        .map_err(|err| io::Error::other(format!("serialize mount plan: {err}")))?;
    fs::write(&path, format!("{json}\n"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guest::concurrent::mount_profile;

    #[test]
    fn compiles_builtin_profile_across_modes() -> io::Result<()> {
        let profile = mount_profile::profile()?;
        for (mode, hwbinder, has_policy) in [
            ("--prepare-worker", false, true),
            ("--guest-hwbinder-worker", true, true),
            ("--binder-probe-worker", false, false),
        ] {
            let plan = compile(&CompileInput {
                profile: &profile,
                mode,
                hwbinder,
                has_policy,
            })?;
            plan.validate()?;
            assert_eq!(plan.hwbinder, hwbinder);
            assert_eq!(plan.has_policy, has_policy);
            assert_eq!(
                plan.host_binds
                    .iter()
                    .any(|b| b.guest_target == "vendor"),
                !hwbinder
            );
            assert_eq!(
                plan.host_binds
                    .iter()
                    .any(|b| b.guest_target == "sys/fs/selinux/context"),
                has_policy
            );
        }
        Ok(())
    }

    #[test]
    fn round_trips_json_and_writes_plan_file() -> io::Result<()> {
        let profile = mount_profile::profile()?;
        let plan = compile(&CompileInput {
            profile: &profile,
            mode: "--prepare-worker",
            hwbinder: false,
            has_policy: true,
        })?;
        let json = serde_json::to_string_pretty(&plan).map_err(io::Error::other)?;
        let decoded: MountPlan = serde_json::from_str(&json).map_err(io::Error::other)?;
        assert_eq!(plan, decoded);

        let dir = std::env::temp_dir().join(format!("ssal-mount-plan-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let written = write_plan(&dir, &plan)?;
        assert!(written.is_file());
        let file_plan: MountPlan =
            serde_json::from_str(&fs::read_to_string(&written)?).map_err(io::Error::other)?;
        assert_eq!(plan, file_plan);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
