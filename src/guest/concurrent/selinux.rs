//! Guest SELinux rules for Concurrent Mode services.
use super::{native, BTreeMap, Plan};

pub(super) const SYSTEM_SUSPEND_DOMAIN: &str = "system_suspend";

fn declare_private_type(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
    original: &str,
) -> std::io::Result<String> {
    let owned = format!("ssal_{}_owned", plan.id);
    let name = format!("ssal_{}_{original}", plan.id);
    if plan.attributes.contains_key(original) || plan.types.insert(original.into(), name.clone()).is_some() {
        return Err(std::io::Error::other(format!("Guest HAL policy name collision: {original}")));
    }
    let declaration = format!("type {name} {owned}");
    native::record(native_rules, declaration.clone(), 4, 0, &[&name, &owned]);
    plan.declarations.push(declaration);
    Ok(name)
}

// Add private Guest HAL domains after GSI policy expansion so they inherit no Host HAL attributes.
fn add_private_hal_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
    domain_name: &str,
    exec_name: &str,
    service_types: &[&str],
    client_domains: &[&str],
) -> std::io::Result<()> {
    let [Some(manager), Some(binder), Some(system_file)] =
        ["servicemanager", "binder_device", "system_file"].map(|name| plan.types.get(name).cloned())
    else {
        return Ok(());
    };
    let resolved_services: Vec<String> = service_types
        .iter()
        .filter_map(|name| plan.types.get(*name).cloned())
        .collect();
    if resolved_services.is_empty() {
        return Ok(());
    }
    let resolved_clients: Vec<String> = client_domains
        .iter()
        .filter_map(|name| plan.types.get(*name).cloned())
        .collect();
    let domain = declare_private_type(plan, native_rules, domain_name)?;
    let exec = declare_private_type(plan, native_rules, exec_name)?;
    plan.domains.insert(domain.clone());
    let mut rules: Vec<(String, String, &'static str, &'static [&'static str])> = vec![
        (exec.clone(), "labeledfs".into(), "filesystem", &["associate"]),
        (exec.clone(), "tmpfs".into(), "filesystem", &["associate"]),
        (
            domain.clone(),
            exec,
            "file",
            &["entrypoint", "execute", "read", "open", "getattr", "map"],
        ),
        (domain.clone(), system_file.clone(), "dir", &["search", "getattr"]),
        (
            domain.clone(),
            system_file,
            "file",
            &["execute", "read", "open", "getattr", "map"],
        ),
        (domain.clone(), "rootfs".into(), "dir", &["search"]),
        (domain.clone(), "rootfs".into(), "lnk_file", &["read", "getattr"]),
        (domain.clone(), "tmpfs".into(), "dir", &["search"]),
        (domain.clone(), "device".into(), "dir", &["search"]),
        (domain.clone(), "proc".into(), "dir", &["search"]),
        (domain.clone(), "proc".into(), "lnk_file", &["read"]),
        (
            domain.clone(),
            domain.clone(),
            "dir",
            &["read", "open", "getattr", "search"],
        ),
        (domain.clone(), domain.clone(), "file", &["read", "open", "getattr"]),
        (domain.clone(), domain.clone(), "lnk_file", &["read", "getattr"]),
        (
            domain.clone(),
            domain.clone(),
            "process",
            &["fork", "getattr", "getsched"],
        ),
        (
            domain.clone(),
            domain.clone(),
            "unix_dgram_socket",
            &["create", "connect", "write", "getattr", "getopt", "setopt", "shutdown"],
        ),
        (domain.clone(), "labeledfs".into(), "filesystem", &["getattr"]),
        (domain.clone(), "ksu".into(), "fd", &["use"]),
        // Private HALs can inherit provider input and log output pipes from the launcher.
        (domain.clone(), "ksu".into(), "fifo_file", &["read", "write", "getattr"]),
        (
            domain.clone(),
            "null_device".into(),
            "chr_file",
            &["read", "write", "open", "getattr"],
        ),
        (
            domain.clone(),
            "random_device".into(),
            "chr_file",
            &["read", "open", "getattr"],
        ),
        (
            domain.clone(),
            binder.clone(),
            "chr_file",
            &["read", "write", "open", "getattr", "ioctl", "map"],
        ),
        (domain.clone(), binder, "dir", &["search"]),
        (domain.clone(), manager.clone(), "binder", &["call", "transfer"]),
        (manager, domain.clone(), "binder", &["call", "transfer"]),
    ];
    for service in &resolved_services {
        rules.push((
            domain.clone(),
            service.clone(),
            "service_manager",
            &["add", "find"],
        ));
    }
    for client in &resolved_clients {
        rules.push((domain.clone(), client.clone(), "binder", &["call", "transfer"]));
        rules.push((client.clone(), domain.clone(), "binder", &["call", "transfer"]));
        for service in &resolved_services {
            rules.push((client.clone(), service.clone(), "service_manager", &["find"]));
        }
    }
    for (target, class, permissions) in [
        (
            "system_linker_exec",
            "file",
            &["execute", "read", "open", "getattr", "map"][..],
        ),
        ("system_linker_exec", "lnk_file", &["read", "getattr"]),
        ("system_lib_file", "dir", &["search", "getattr"]),
        (
            "system_lib_file",
            "file",
            &["execute", "read", "open", "getattr", "map"],
        ),
        ("system_lib_file", "lnk_file", &["read", "getattr"]),
        ("apex_mnt_dir", "dir", &["search", "getattr"]),
        ("apex_mnt_dir", "lnk_file", &["read", "getattr"]),
        ("linkerconfig_file", "dir", &["search"]),
        ("linkerconfig_file", "file", &["read", "open", "getattr"]),
        (
            "system_linker_config_file",
            "file",
            &["read", "open", "getattr"],
        ),
        ("properties_device", "dir", &["search", "getattr"]),
        ("socket_device", "dir", &["search"]),
        ("logdw_socket", "sock_file", &["write"]),
        ("logd", "unix_dgram_socket", &["sendto"]),
        ("device", "dir", &["search"]),
        ("build_prop", "file", &["read", "open", "getattr", "map"]),
        ("debug_prop", "file", &["read", "open", "getattr", "map"]),
        ("property_info", "file", &["read", "open", "getattr", "map"]),
        (
            "properties_serial",
            "file",
            &["read", "open", "getattr", "map"],
        ),
        (
            "properties_device",
            "file",
            &["read", "open", "getattr", "map"],
        ),
        (
            "bionic_linker_16kb_app_compat_prop",
            "file",
            &["read", "open", "getattr", "map"],
        ),
    ] {
        if let Some(target) = plan.types.get(target) {
            rules.push((domain.clone(), target.clone(), class, permissions));
        }
    }
    for (source, target, class, permissions) in rules {
        let rule = format!(
            "allow {source} {target} {class} {{ {} }}",
            permissions.join(" ")
        );
        for permission in permissions {
            native::record(
                native_rules,
                rule.clone(),
                1,
                1,
                &[&source, &target, class, permission],
            );
        }
        plan.rules.insert(rule);
    }
    Ok(())
}

pub(super) fn add_health_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_health",
        "ssal_health_exec",
        &["hal_health_service"],
        &["system_server", "storaged"],
    )
}

pub(super) fn add_gatekeeper_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_gatekeeper",
        "ssal_gatekeeper_exec",
        &["hal_gatekeeper_service"],
        &["system_server", "gatekeeperd", "keystore"],
    )
}

pub(super) fn add_keymint_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_keymint",
        "ssal_keymint_exec",
        &[
            "hal_keymint_service",
            "hal_sharedsecret_service",
            "hal_secureclock_service",
        ],
        &["system_server", "keystore", "vold", "credstore"],
    )
}

pub(super) fn add_system_suspend_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) {
    // Only the launcher supplies the connected broker socket to this Guest domain.
    if let Some(domain) = plan.types.get(SYSTEM_SUSPEND_DOMAIN) {
        let rule = format!("allow {domain} ksu unix_stream_socket {{ read write shutdown }}");
        for permission in ["read", "write", "shutdown"] {
            native::record(
                native_rules,
                rule.clone(),
                1,
                1,
                &[domain, "ksu", "unix_stream_socket", permission],
            );
        }
        plan.rules.insert(rule);
    }
}

pub(super) fn add_thermal_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_thermal",
        "ssal_thermal_exec",
        &["hal_thermal_service"],
        &["system_server"],
    )
}

pub(super) fn add_sensors_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_sensors",
        "ssal_sensors_exec",
        &["hal_sensors_service"],
        &["system_server"],
    )?;
    if let Some(domain) = plan.types.get("ssal_sensors").cloned() {
        let mut extra: Vec<(String, &'static str, &'static [&'static str])> = vec![
            ("ksu".into(), "unix_stream_socket", &["read", "write", "shutdown"]),
            ("tmpfs".into(), "file", &["read", "write", "map", "getattr"]),
        ];
        for (target, class, perms) in [
            ("system_server", "fd", &["use"][..]),
            ("system_server_tmpfs", "file", &["read", "write", "map", "getattr"]),
            ("ashmem_device", "chr_file", &["read", "write", "map", "getattr", "ioctl"]),
            ("ashmem_libcutils_device", "chr_file", &["read", "write", "map", "getattr", "ioctl"]),
        ] {
            if let Some(resolved) = plan
                .types
                .get(target)
                .or_else(|| plan.attributes.get(target))
                .cloned()
            {
                extra.push((resolved, class, perms));
            }
        }
        for (target, class, permissions) in extra {
            let rule = format!(
                "allow {domain} {target} {class} {{ {} }}",
                permissions.join(" ")
            );
            for permission in permissions {
                native::record(
                    native_rules,
                    rule.clone(),
                    1,
                    1,
                    &[&domain, &target, class, permission],
                );
            }
            plan.rules.insert(rule);
        }
        for original in ["ashmem_device", "ashmem_libcutils_device"] {
            if let Some(target) = plan.types.get(original) {
                // FMQ validates the backing region using ASHMEM_GET_SIZE before mapping.
                let rule = format!("allowxperm {domain} {target} chr_file ioctl 0x7704");
                native::record(
                    native_rules,
                    rule.clone(),
                    2,
                    1,
                    &[&domain, target, "chr_file", "ioctl", "0x7704"],
                );
                plan.rules.insert(format!("allowxperm {domain} {target} chr_file ioctl {{ 0x7704 }}"));
            }
        }
    }
    Ok(())
}

pub(super) fn add_vibrator_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_vibrator",
        "ssal_vibrator_exec",
        &["hal_vibrator_service"],
        &["system_server"],
    )?;
    if let Some(domain) = plan.types.get("ssal_vibrator").cloned() {
        let rule = format!("allow {domain} ksu unix_stream_socket {{ read write shutdown }}");
        for permission in ["read", "write", "shutdown"] {
            native::record(
                native_rules,
                rule.clone(),
                1,
                1,
                &[&domain, "ksu", "unix_stream_socket", permission],
            );
        }
        plan.rules.insert(rule);
    }
    Ok(())
}

pub(super) fn add_bluetooth_manager_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_bluetooth_manager",
        "ssal_bluetooth_manager_exec",
        &["bluetooth_manager_service"],
        &[
            "system_server",
            "system_app",
            "platform_app",
            "priv_app",
            "untrusted_app",
        ],
    )
}

pub(super) fn add_wifi_agent_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    let (Some(shell), Some(wifi_service)) = (
        plan.types.get("shell").cloned(),
        plan.types.get("wifi_service").cloned(),
    ) else {
        return Ok(());
    };
    let mut rules: Vec<(String, String, &'static str, &'static [&'static str])> = vec![(
        shell.clone(),
        wifi_service,
        "service_manager",
        &["add", "find"],
    )];
    for client_name in [
        "system_server",
        "system_app",
        "platform_app",
        "priv_app",
        "untrusted_app",
        "untrusted_app_32",
        "untrusted_app_30",
        "untrusted_app_29",
        "untrusted_app_27",
        "untrusted_app_25",
        "shell",
    ] {
        let Some(client) = plan.types.get(client_name).cloned() else {
            continue;
        };
        rules.push((client.clone(), shell.clone(), "binder", &["call", "transfer"]));
        rules.push((shell.clone(), client.clone(), "binder", &["transfer"]));
        rules.push((shell.clone(), client.clone(), "fd", &["use"]));
        rules.push((shell.clone(), client, "fifo_file", &["write"]));
    }
    for (source, target, class, permissions) in rules {
        let rule = format!(
            "allow {source} {target} {class} {{ {} }}",
            permissions.join(" ")
        );
        for permission in permissions {
            native::record(
                native_rules,
                rule.clone(),
                1,
                1,
                &[&source, &target, class, permission],
            );
        }
        plan.rules.insert(rule);
    }
    Ok(())
}

pub(super) fn add_camera_rules(
    plan: &mut Plan,
    native_rules: &mut BTreeMap<String, Vec<native::PolicyCommand>>,
) -> std::io::Result<()> {
    add_private_hal_rules(
        plan,
        native_rules,
        "ssal_camera",
        "ssal_camera_exec",
        &["hal_camera_service"],
        &["cameraserver"],
    )?;
    if let Some(domain) = plan.types.get("ssal_camera").cloned() {
        let mls_rule = format!("typeattribute {domain} mlstrustedsubject");
        native::record(
            native_rules,
            mls_rule.clone(),
            5,
            0,
            &[&domain, "mlstrustedsubject"],
        );
        plan.rules.insert(mls_rule);
        let ring = declare_private_type(plan, native_rules, "ssal_camera_ring")?;
        plan.domains.insert(ring.clone());
        for (source, target, class, permissions) in [
            ("ksu", ring.as_str(), "process", &["dyntransition"][..]),
            (&ring, "ksu", "process", &["sigchld"][..]),
            (&ring, "ksu", "fd", &["use"][..]),
            (&ring, "ksu", "unix_stream_socket", &["write"][..]),
            (&ring, "proc", "dir", &["search"][..]),
            (&ring, "proc", "lnk_file", &["read"][..]),
            (&ring, &ring, "dir", &["search"][..]),
            (&ring, &ring, "lnk_file", &["read"][..]),
            (&ring, "tmpfs", "file", &["open", "read"][..]),
            (&domain, &ring, "fd", &["use"][..]),
        ] {
            let rule = format!("allow {source} {target} {class} {{ {} }}", permissions.join(" "));
            for permission in permissions {
                native::record(native_rules, rule.clone(), 1, 1, &[source, target, class, permission]);
            }
            plan.rules.insert(rule);
        }
        for (target, class, permissions) in [
            ("appdomain", "fd", &["use"][..]),
            ("appdomain_tmpfs", "file", &["open", "read"][..]),
        ] {
            if let Some(resolved) = plan
                .types
                .get(target)
                .or_else(|| plan.attributes.get(target))
                .cloned()
            {
                let rule = format!("allow {ring} {resolved} {class} {{ {} }}", permissions.join(" "));
                for permission in permissions {
                    native::record(
                        native_rules,
                        rule.clone(),
                        1,
                        1,
                        &[&ring, &resolved, class, permission],
                    );
                }
                plan.rules.insert(rule);
            }
        }
        let mut extra: Vec<(String, &'static str, &'static [&'static str])> = vec![
            ("ksu".into(), "unix_stream_socket", &["getattr", "read", "write", "shutdown"]),
            ("tmpfs".into(), "file", &["read", "write", "map", "getattr"]),
            ("appdomain_tmpfs".into(), "file", &["read", "map", "getattr"]),
            ("untrusted_app_tmpfs".into(), "file", &["read", "map", "getattr"]),
        ];
        for (target, class, perms) in [
            ("cameraserver", "fd", &["use"][..]),
            ("surfaceflinger", "fd", &["use"][..]),
            ("hal_graphics_composer_default", "fd", &["use"][..]),
            ("system_server", "fd", &["use"][..]),
            ("appdomain", "fd", &["use"][..]),
            ("appdomain_tmpfs", "file", &["read", "map", "getattr"][..]),
            ("ashmem_device", "chr_file", &["read", "write", "map", "getattr", "ioctl"]),
            ("ashmem_libcutils_device", "chr_file", &["read", "write", "map", "getattr", "ioctl"]),
            ("dmabuf_system_heap_device", "chr_file", &["read", "write", "map", "getattr", "ioctl"]),
            ("ion_device", "chr_file", &["read", "write", "map", "getattr", "ioctl"]),
            ("vendor_file", "dir", &["search", "getattr", "read", "open"]),
            ("vendor_file", "file", &["read", "open", "getattr", "map", "execute"]),
            ("same_process_hal_file", "dir", &["search", "getattr", "read", "open"]),
            ("same_process_hal_file", "file", &["read", "open", "getattr", "map", "execute"]),
            ("servicemanager_prop", "file", &["read", "open", "getattr", "map"]),
            ("hwservicemanager_prop", "file", &["read", "open", "getattr", "map"]),
            ("hwbinder_device", "chr_file", &["read", "write", "open", "ioctl", "map", "getattr"]),
            ("hwservicemanager", "binder", &["call", "transfer"]),
        ] {
            if let Some(resolved) = plan
                .types
                .get(target)
                .or_else(|| plan.attributes.get(target))
                .cloned()
            {
                extra.push((resolved, class, perms));
            }
        }
        for (target, class, permissions) in extra {
            let rule = format!(
                "allow {domain} {target} {class} {{ {} }}",
                permissions.join(" ")
            );
            for permission in permissions {
                native::record(
                    native_rules,
                    rule.clone(),
                    1,
                    1,
                    &[&domain, &target, class, permission],
                );
            }
            plan.rules.insert(rule);
        }
        for original in ["ashmem_device", "ashmem_libcutils_device"] {
            if let Some(target) = plan.types.get(original) {
                let rule = format!("allowxperm {domain} {target} chr_file ioctl 0x7704");
                native::record(
                    native_rules,
                    rule.clone(),
                    2,
                    1,
                    &[&domain, target, "chr_file", "ioctl", "0x7704"],
                );
                plan.rules.insert(format!("allowxperm {domain} {target} chr_file ioctl {{ 0x7704 }}"));
            }
        }
        if let Some(hwsm) = plan.types.get("hwservicemanager").cloned() {
            let perms = ["call", "transfer"];
            let rule = format!("allow {hwsm} {domain} binder {{ {} }}", perms.join(" "));
            for permission in perms {
                native::record(
                    native_rules,
                    rule.clone(),
                    1,
                    1,
                    &[&hwsm, &domain, "binder", permission],
                );
            }
            plan.rules.insert(rule);
        }
        if let Some(cameraserver) = plan.types.get("cameraserver").cloned() {
            for (target, class, perms) in [
                (domain.as_str(), "binder", &["call", "transfer"][..]),
                (domain.as_str(), "fd", &["use"][..]),
                ("tmpfs", "file", &["read", "write", "map", "getattr"][..]),
            ] {
                let rule = format!(
                    "allow {cameraserver} {target} {class} {{ {} }}",
                    perms.join(" ")
                );
                for permission in perms {
                    native::record(
                        native_rules,
                        rule.clone(),
                        1,
                        1,
                        &[&cameraserver, target, class, permission],
                    );
                }
                plan.rules.insert(rule);
            }
        }
    }
    Ok(())
}
