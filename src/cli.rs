use ssal::unix::{valid_image_name, Request, VERSION};

const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "shell",
        "[PROFILE_NAME]",
        "Open an independent Guest shell with a PTY",
    ),
    (
        "exec",
        "[PROFILE_NAME] -- COMMAND [ARG]...",
        "Execute a command in the Guest environment",
    ),
    ("status", "", "Show images, profiles and background jobs"),
    ("logs", "", "Show daemon logs"),
    (
        "logcat",
        "[-d]",
        "Stream the running Guest profile's captured Android logs",
    ),
    (
        "avc",
        "<on|log|off>",
        "Capture audited SELinux events in a dedicated Host trace buffer",
    ),
    (
        "doctor",
        "[PROFILE_NAME]",
        "Check the daemon or a guest profile",
    ),
    (
        "image",
        "add IMAGE_NAME PATH | add-fd IMAGE_NAME | remove IMAGE_NAME",
        "Manage registered raw ext4 system images",
    ),
    (
        "profile",
        "create IMAGE_NAME [PROFILE_NAME] | remove PROFILE_NAME",
        "Manage guest profiles and independent userdata",
    ),
    (
        "add",
        "IMAGE_NAME PATH",
        "Copy and register a raw ext4 system image",
    ),
    (
        "add-fd",
        "IMAGE_NAME",
        "Copy and register a raw ext4 system image from stdin",
    ),
    (
        "allow",
        "PACKAGE_NAME",
        "Allow a Host package UID for presenter socket access",
    ),
    (
        "surface-admin",
        "status|selection|grant [PACKAGE_NAME]|revoke [PACKAGE_NAME]",
        "Manage the registered Host SSAL manager app",
    ),
    (
        "relay",
        "status|list|list-installed|allow PKG|revoke PKG|stop-for-restart",
        "Manage Host relay daemon and allowed Host packages",
    ),
    (
        "create",
        "IMAGE_NAME [PROFILE_NAME]",
        "Create a profile with independent userdata",
    ),
    (
        "config",
        "PROFILE_NAME [KEY [VALUE]]",
        "Show all profile settings as JSON or get/set one value",
    ),
    (
        "remove",
        "PROFILE_NAME",
        "Permanently delete a profile and its userdata",
    ),
    (
        "prepare",
        "[OPTION]... PROFILE_NAME",
        "Validate guest mounts without starting Android",
    ),
    (
        "start",
        "[OPTION]... PROFILE_NAME",
        "Start the prepared Guest Android session",
    ),
    (
        "stop",
        "[PROFILE_NAME]",
        "Stop the running Guest Android session",
    ),
    (
        "switch",
        "IMAGE_NAME",
        "Switch systems (currently unavailable)",
    ),
    ("return", "", "Return to One UI (currently unavailable)"),
    (
        "probe-binder",
        "PROFILE_NAME",
        "Run the isolated Binder probe",
    ),
    (
        "probe-selinux-transition",
        "PROFILE_NAME",
        "Check SELinux transitions",
    ),
    (
        "probe-servicemanager-preflight",
        "PROFILE_NAME",
        "Check servicemanager prerequisites",
    ),
    (
        "probe-servicemanager-runtime-preflight",
        "PROFILE_NAME",
        "Check the private Binder runtime environment",
    ),
    (
        "probe-servicemanager",
        "PROFILE_NAME",
        "Run the servicemanager probe",
    ),
    (
        "probe-guest-data",
        "PROFILE_NAME",
        "Run the guest data isolation probe",
    ),
    (
        "probe",
        "KIND [OPTION]...",
        "Run an opt-in lock namespace probe",
    ),
    ("stop-for-restart", "", "Stop the daemon for module restart"),
];

pub enum Action {
    Shell {
        profile: Option<String>,
        command: Vec<String>,
    },
    Help(Option<String>),
    Version,
    Probe,
    Avc(Avc),
    Relay(Vec<String>),
    AddFd(Request),
    Request(Request, Option<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Avc {
    On,
    Log,
    Off,
}

pub fn help(command: Option<&str>) -> String {
    let mut text = if let Some(command) = command {
        let (_, operands, description) = COMMANDS.iter().find(|c| c.0 == command).unwrap();
        format!("Usage: ssal {command} {operands}\n{description}\n")
    } else {
        let mut text = String::from("Usage: ssal [OPTION] COMMAND [ARG]...\nSSAL - System Switching Abstraction Layer\n\nCommands:\n");
        for (name, _, description) in COMMANDS.iter().filter(|c| c.0 != "stop-for-restart") {
            text.push_str(&format!("  {name:<40} {description}\n"));
        }
        text
    };
    text.push_str("\nOptions:\n  -h, --help       Display this help and exit\n");
    if command.is_none() {
        text.push_str("  -V, --version    Display version and exit\n\nUse 'ssal COMMAND --help' for command usage.\n");
    }
    if command == Some("prepare") {
        text.push_str("      --regen       Regenerate guest preparation artifacts\n      --native      Use the native KernelSU SELinux backend\n      --permissive  Set Guest domains permissive and skip their Enforcing guards\n      --audit       Omit dontaudit rules so Guest denials are audited\n");
    }
    if command == Some("start") {
        text.push_str("      --debug       Override guest debug properties (userdebug/adb)\n");
    }
    if command == Some("logcat") {
        text.push_str("  -d               Dump captured logs and exit\n");
    }
    if command == Some("avc") {
        text.push_str("\nRun on the Host with tracefs access. 'on' starts capture, 'log' dumps the current buffer, and 'off' stops capture and retains the buffer.\n");
    }
    if command == Some("probe") {
        text.push_str("\nKinds: lock-sysconfig, lock-rro, lock-mount-plain, lock-mount-context,\n       lock-mount-relabel, lock-target-plain, lock-target-context\nOptions: --dry-run, --execute --acknowledge-risk, --image PATH,\n         --guest-root PATH, --apk PATH, --method METHOD,\n         --sysconfig-image PATH, --sysconfig-sha256 HASH, --fail-at STAGE\n");
    } else {
        text.push_str("\nOptions may precede or follow operands. Use '--' to end option parsing.\nNames: 1-64 ASCII letters, digits, underscores or hyphens.\n");
    }
    text
}

pub fn parse(args: &[String]) -> Result<Action, String> {
    let Some(first) = args.first() else {
        return Err("missing command".into());
    };
    if first == "--lock-probe-child" {
        return Ok(Action::Probe);
    }
    if first == "--help" || first == "-h" {
        return Ok(Action::Help(None));
    }
    if first == "--version" || first == "-V" {
        return Ok(Action::Version);
    }
    if first == "help" {
        return match &args[1..] {
            [] => Ok(Action::Help(None)),
            [name] if COMMANDS.iter().any(|c| c.0 == name) => Ok(Action::Help(Some(name.clone()))),
            _ => Err("expected 'help [COMMAND]' with a known command".into()),
        };
    }
    let (command, usage, _) = COMMANDS.iter().find(|c| c.0 == first).ok_or_else(|| {
        if first.starts_with('-') {
            format!("unrecognized option '{first}'")
        } else {
            format!("unknown command '{first}'")
        }
    })?;
    if matches!(*command, "shell" | "exec") {
        let tail = &args[1..];
        if matches!(tail.first().map(String::as_str), Some("-h" | "--help")) {
            return Ok(Action::Help(Some(first.clone())));
        }
        let separator = tail.iter().position(|arg| arg == "--");
        let names = &tail[..separator.unwrap_or(tail.len())];
        if names.len() > 1
            || names
                .first()
                .is_some_and(|name| !valid_image_name(name) || name.starts_with('-'))
        {
            return Err(format!(
                "{command}: expected at most one valid profile name"
            ));
        }
        let words = separator
            .map(|index| tail[index + 1..].to_vec())
            .unwrap_or_default();
        if (*command == "exec" && words.is_empty()) || (*command == "shell" && !words.is_empty()) {
            return Err(format!("Usage: ssal {command} {usage}"));
        }
        return Ok(Action::Shell {
            profile: names.first().cloned(),
            command: words,
        });
    }
    // The probe has its own value-taking parser and execution safety checks.
    if *command == "probe" {
        return if matches!(args.get(1).map(String::as_str), Some("-h" | "--help")) {
            Ok(Action::Help(Some(first.clone())))
        } else {
            Ok(Action::Probe)
        };
    }
    if *command == "relay" {
        return if matches!(args.get(1).map(String::as_str), Some("-h" | "--help")) {
            Ok(Action::Help(Some(first.clone())))
        } else {
            Ok(Action::Relay(args[1..].to_vec()))
        };
    }
    if *command == "image" {
        return parse_image_command(&args[1..]);
    }
    if *command == "profile" {
        return parse_profile_command(&args[1..]);
    }
    let mut operands = Vec::new();
    let mut options = true;
    let mut force_regen = false;
    let mut native_sepolicy = false;
    let mut permissive = false;
    let mut audit = false;
    let mut debug = false;
    let mut dump_logs = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "--" if options => options = false,
            "-h" | "--help" if options => return Ok(Action::Help(Some(first.clone()))),
            "--regen" if options && *command == "prepare" => force_regen = true,
            "--native" if options && *command == "prepare" => native_sepolicy = true,
            "--permissive" if options && *command == "prepare" => permissive = true,
            "--audit" if options && *command == "prepare" => audit = true,
            "--debug" if options && *command == "start" => debug = true,
            "-d" if options && *command == "logcat" => dump_logs = true,
            _ if options && arg.starts_with('-') && arg != "-" => {
                return Err(format!("{command}: unrecognized option '{arg}'"));
            }
            _ => operands.push(arg.clone()),
        }
    }
    let (minimum, maximum) = match *command {
        "doctor" | "stop" => (0, 1),
        "create" | "surface-admin" => (1, 2),
        "config" => (1, 3),
        "add" => (2, 2),
        "status" | "logs" | "logcat" | "return" | "stop-for-restart" => (0, 0),
        _ => (1, 1),
    };
    if operands.len() < minimum || operands.len() > maximum {
        return Err(format!(
            "{command}: {} operand\nUsage: ssal {command} {usage}",
            if operands.len() < minimum {
                "missing"
            } else {
                "unexpected"
            }
        ));
    }
    if *command == "avc" {
        return match operands[0].as_str() {
            "on" => Ok(Action::Avc(Avc::On)),
            "log" => Ok(Action::Avc(Avc::Log)),
            "off" => Ok(Action::Avc(Avc::Off)),
            _ => Err(format!("Usage: ssal {command} {usage}")),
        };
    }
    if *command == "allow" {
        let name = &operands[0];
        if name.is_empty()
            || name.len() > 128
            || !name.contains('.')
            || name.starts_with('.')
            || name.ends_with('.')
            || name.contains("..")
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
        {
            return Err(format!("allow: invalid package name '{name}'"));
        }
    } else if *command == "surface-admin" {
        match operands.as_slice() {
            [action] if matches!(action.as_str(), "status" | "selection" | "grant" | "revoke") => {}
            [action, package] if matches!(action.as_str(), "grant" | "revoke")
                && ssal::relay::allowlist::valid_package_name(package) => {}
            _ => return Err(format!("Usage: ssal {command} {usage}")),
        }
    } else {
        let check_count = match *command {
            "add" => 1,
            "config" => 2,
            _ => operands.len(),
        };
        for name in operands.iter().take(check_count) {
            if !valid_image_name(name) {
                return Err(format!("{command}: invalid name '{name}' (expected 1-64 ASCII letters, digits, '_' or '-')"));
            }
        }
    }
    let mut request = Request {
        version: VERSION,
        command: if dump_logs {
            "logcat-dump".into()
        } else {
            first.clone()
        },
        image_name: None,
        profile_name: None,
        force_regen,
        native_sepolicy,
        permissive,
        audit,
        debug,
        from_app_relay: false,
        config_key: None,
        config_value: None,
    };
    let mut path = None;
    match *command {
        "add" => {
            request.image_name = Some(operands[0].clone());
            path = Some(operands[1].clone());
        }
        "add-fd" => {
            request.command = "add".into();
            request.image_name = Some(operands[0].clone());
            return Ok(Action::AddFd(request));
        }
        "create" | "switch" => {
            request.image_name = Some(operands[0].clone());
            request.profile_name = operands.get(1).cloned();
        }
        "config" => {
            request.profile_name = Some(operands[0].clone());
            request.config_key = operands.get(1).cloned();
            request.config_value = operands.get(2).cloned();
        }
        "surface-admin" => {
            request.profile_name = operands.first().cloned();
            request.config_value = operands.get(1).cloned();
        }
        _ => request.profile_name = operands.first().cloned(),
    }
    Ok(Action::Request(request, path))
}

fn empty_request(command: &str) -> Request {
    Request {
        version: VERSION,
        command: command.into(),
        image_name: None,
        profile_name: None,
        force_regen: false,
        native_sepolicy: false,
        permissive: false,
        audit: false,
        debug: false,
        from_app_relay: false,
        config_key: None,
        config_value: None,
    }
}

fn parse_subcommand_operands(
    scope: &str,
    subcommand: &str,
    args: &[String],
    minimum: usize,
    maximum: usize,
    usage: &str,
) -> Result<Vec<String>, String> {
    let mut operands = Vec::new();
    let mut options = true;
    for arg in args {
        match arg.as_str() {
            "--" if options => options = false,
            "-h" | "--help" if options => return Err(format!("Usage: ssal {scope} {usage}")),
            _ if options && arg.starts_with('-') && arg != "-" => {
                return Err(format!("{scope} {subcommand}: unrecognized option '{arg}'"));
            }
            _ => operands.push(arg.clone()),
        }
    }
    if operands.len() < minimum || operands.len() > maximum {
        return Err(format!(
            "{scope} {subcommand}: {} operand\nUsage: ssal {scope} {usage}",
            if operands.len() < minimum {
                "missing"
            } else {
                "unexpected"
            }
        ));
    }
    Ok(operands)
}

fn parse_image_command(args: &[String]) -> Result<Action, String> {
    let Some(sub) = args.first() else {
        return Err("image: missing subcommand\nUsage: ssal image <add IMAGE_NAME PATH | add-fd IMAGE_NAME | remove IMAGE_NAME>".into());
    };
    if matches!(sub.as_str(), "-h" | "--help") {
        return Ok(Action::Help(Some("image".into())));
    }
    match sub.as_str() {
        "add" => {
            let operands = parse_subcommand_operands("image", "add", &args[1..], 2, 2, "add IMAGE_NAME PATH")?;
            if !valid_image_name(&operands[0]) {
                return Err(format!("image add: invalid name '{}' (expected 1-64 ASCII letters, digits, '_' or '-')", operands[0]));
            }
            let mut request = empty_request("add");
            request.image_name = Some(operands[0].clone());
            Ok(Action::Request(request, Some(operands[1].clone())))
        }
        "add-fd" => {
            let operands = parse_subcommand_operands("image", "add-fd", &args[1..], 1, 1, "add-fd IMAGE_NAME")?;
            if !valid_image_name(&operands[0]) {
                return Err(format!("image add-fd: invalid name '{}' (expected 1-64 ASCII letters, digits, '_' or '-')", operands[0]));
            }
            let mut request = empty_request("add");
            request.image_name = Some(operands[0].clone());
            Ok(Action::AddFd(request))
        }
        "remove" => {
            let operands = parse_subcommand_operands("image", "remove", &args[1..], 1, 1, "remove IMAGE_NAME")?;
            if !valid_image_name(&operands[0]) {
                return Err(format!("image remove: invalid name '{}' (expected 1-64 ASCII letters, digits, '_' or '-')", operands[0]));
            }
            let mut request = empty_request("image-remove");
            request.image_name = Some(operands[0].clone());
            Ok(Action::Request(request, None))
        }
        _ => Err(format!("image: unknown subcommand '{sub}'\nUsage: ssal image <add IMAGE_NAME PATH | add-fd IMAGE_NAME | remove IMAGE_NAME>")),
    }
}

fn parse_profile_command(args: &[String]) -> Result<Action, String> {
    let Some(sub) = args.first() else {
        return Err("profile: missing subcommand\nUsage: ssal profile <create IMAGE_NAME [PROFILE_NAME] | remove PROFILE_NAME>".into());
    };
    if matches!(sub.as_str(), "-h" | "--help") {
        return Ok(Action::Help(Some("profile".into())));
    }
    match sub.as_str() {
        "create" => {
            let operands = parse_subcommand_operands("profile", "create", &args[1..], 1, 2, "create IMAGE_NAME [PROFILE_NAME]")?;
            for name in &operands {
                if !valid_image_name(name) {
                    return Err(format!("profile create: invalid name '{name}' (expected 1-64 ASCII letters, digits, '_' or '-')"));
                }
            }
            let mut request = empty_request("create");
            request.image_name = Some(operands[0].clone());
            request.profile_name = operands.get(1).cloned();
            Ok(Action::Request(request, None))
        }
        "remove" => {
            let operands = parse_subcommand_operands("profile", "remove", &args[1..], 1, 1, "remove PROFILE_NAME")?;
            if !valid_image_name(&operands[0]) {
                return Err(format!("profile remove: invalid name '{}' (expected 1-64 ASCII letters, digits, '_' or '-')", operands[0]));
            }
            let mut request = empty_request("remove");
            request.profile_name = Some(operands[0].clone());
            Ok(Action::Request(request, None))
        }
        _ => Err(format!("profile: unknown subcommand '{sub}'\nUsage: ssal profile <create IMAGE_NAME [PROFILE_NAME] | remove PROFILE_NAME>")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(args: &[&str]) -> Result<Action, String> {
        parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn manager_selection_accepts_only_package_operands_on_grant_or_revoke() {
        for action in ["grant", "revoke"] {
            let Action::Request(request, None) =
                parse_words(&["surface-admin", action, "com.example.manager"]).unwrap()
            else {
                panic!("expected a manager request");
            };
            assert_eq!(request.profile_name.as_deref(), Some(action));
            assert_eq!(request.config_value.as_deref(), Some("com.example.manager"));
            assert!(parse_words(&["surface-admin", action, "not a package"]).is_err());
        }
        assert!(parse_words(&["surface-admin", "selection", "com.example.manager"]).is_err());
    }

    #[test]
    fn shell_and_exec_preserve_command_arguments() {
        let Action::Shell { profile, command } = parse_words(&[
            "exec",
            "one",
            "--",
            "/system/bin/sh",
            "-c",
            "printf '%s' 'a b'",
            "--help",
        ])
        .unwrap() else {
            panic!()
        };
        assert_eq!(profile.as_deref(), Some("one"));
        assert_eq!(
            command,
            ["/system/bin/sh", "-c", "printf '%s' 'a b'", "--help"]
        );
        assert!(matches!(
            parse_words(&["shell"]),
            Ok(Action::Shell { profile: None, .. })
        ));
        for args in [
            vec!["exec"],
            vec!["exec", "--"],
            vec!["exec", "one", "id"],
            vec!["shell", "../host"],
            vec!["shell", "--", "id"],
        ] {
            assert!(parse_words(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn help_and_version_do_not_need_daemon() {
        for args in [
            vec!["--help"],
            vec!["-h"],
            vec!["help"],
            vec!["prepare", "--help"],
            vec!["help", "prepare"],
            vec!["probe", "--help"],
        ] {
            assert!(matches!(parse_words(&args), Ok(Action::Help(_))));
        }
        assert!(matches!(parse_words(&["--version"]), Ok(Action::Version)));
        for (command, _, _) in COMMANDS {
            assert!(help(Some(command)).contains(&format!("Usage: ssal {command}")));
        }
    }

    #[test]
    fn prepare_options_can_follow_operands() {
        for args in [
            vec![
                "prepare",
                "--regen",
                "--native",
                "--permissive",
                "--audit",
                "profile1",
            ],
            vec![
                "prepare",
                "profile1",
                "--audit",
                "--permissive",
                "--native",
                "--regen",
            ],
        ] {
            let Action::Request(r, _) = parse_words(&args).unwrap() else {
                panic!()
            };
            assert!(r.force_regen && r.native_sepolicy && r.permissive && r.audit);
            assert_eq!(r.profile_name.as_deref(), Some("profile1"));
        }
    }

    #[test]
    fn separator_preserves_names_and_paths() {
        let Action::Request(r, path) = parse_words(&["add", "--", "-image", "--help"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(r.image_name.as_deref(), Some("-image"));
        assert_eq!(path.as_deref(), Some("--help"));
        assert!(parse_words(&["prepare", "--", "--native"]).is_ok());
    }

    #[test]
    fn reject_bad_input_before_connecting() {
        for args in [
            vec![],
            vec!["unknown"],
            vec!["--bad"],
            vec!["status", "extra"],
            vec!["add", "image"],
            vec!["create", "../image"],
            vec!["remove", "bad/name"],
            vec!["status", "--native"],
            vec!["start", "--permissive", "profile1"],
            vec!["start", "--audit", "profile1"],
            vec!["logcat", "profile1"],
            vec!["logs", "-d"],
            vec!["prepare", "--regen"],
        ] {
            assert!(parse_words(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn logcat_defaults_to_following_the_active_profile() {
        for (args, expected) in [
            (&["logcat"][..], "logcat"),
            (&["logcat", "-d"][..], "logcat-dump"),
        ] {
            let Action::Request(request, None) = parse_words(args).unwrap() else {
                panic!()
            };
            assert_eq!(request.command, expected);
            assert_eq!(request.profile_name, None);
        }
    }

    #[test]
    fn avc_accepts_only_known_subcommands() {
        for (word, expected) in [("on", Avc::On), ("log", Avc::Log), ("off", Avc::Off)] {
            assert!(
                matches!(parse_words(&["avc", word]), Ok(Action::Avc(action)) if action == expected)
            );
        }
        assert!(matches!(
            parse_words(&["avc", "--help"]),
            Ok(Action::Help(_))
        ));
        for args in [&["avc"][..], &["avc", "unknown"], &["avc", "log", "extra"]] {
            assert!(parse_words(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn existing_requests_and_internal_commands_are_preserved() {
        for (command, _, _) in COMMANDS.iter().filter(|c| {
            !matches!(
                c.0,
                "probe" | "shell" | "exec" | "avc" | "relay" | "add-fd" | "image" | "profile"
            )
        }) {
            let args = match *command {
                "add" => vec![*command, "image", "/tmp/image.img"],
                "allow" => vec![*command, "alyac.android.ssal"],
                "surface-admin" => vec![*command, "status"],
                "config" => vec![*command, "profile1", "microg", "true"],
                "create" | "switch" => vec![*command, "image"],
                "status" | "logs" | "logcat" | "return" | "stop-for-restart" => vec![*command],
                _ => vec![*command, "profile1"],
            };
            let Action::Request(r, _) = parse_words(&args).unwrap() else {
                panic!()
            };
            assert_eq!(r.command, *command);
            assert_eq!(r.version, VERSION);
        }
        assert!(matches!(
            parse_words(&["--lock-probe-child"]),
            Ok(Action::Probe)
        ));
        let Action::AddFd(add_fd_req) = parse_words(&["add-fd", "lineage23"]).unwrap() else {
            panic!()
        };
        assert_eq!(add_fd_req.command, "add");
        assert_eq!(add_fd_req.image_name.as_deref(), Some("lineage23"));
        assert!(parse_words(&["add-fd"]).is_err());
        assert!(parse_words(&["add-fd", "bad/name"]).is_err());

        let Action::Request(img_add_req, img_path) =
            parse_words(&["image", "add", "lineage23", "/tmp/sys.img"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(img_add_req.command, "add");
        assert_eq!(img_add_req.image_name.as_deref(), Some("lineage23"));
        assert_eq!(img_path.as_deref(), Some("/tmp/sys.img"));

        let Action::AddFd(img_add_fd_req) =
            parse_words(&["image", "add-fd", "lineage23"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(img_add_fd_req.command, "add");
        assert_eq!(img_add_fd_req.image_name.as_deref(), Some("lineage23"));

        let Action::Request(img_rm_req, None) =
            parse_words(&["image", "remove", "lineage23"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(img_rm_req.command, "image-remove");
        assert_eq!(img_rm_req.image_name.as_deref(), Some("lineage23"));

        let Action::Request(prof_create_req, None) =
            parse_words(&["profile", "create", "lineage23", "p1"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(prof_create_req.command, "create");
        assert_eq!(prof_create_req.image_name.as_deref(), Some("lineage23"));
        assert_eq!(prof_create_req.profile_name.as_deref(), Some("p1"));

        let Action::Request(prof_rm_req, None) =
            parse_words(&["profile", "remove", "p1"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(prof_rm_req.command, "remove");
        assert_eq!(prof_rm_req.profile_name.as_deref(), Some("p1"));
    }

    #[test]
    fn config_parses_show_get_and_set() {
        let Action::Request(show_req, None) = parse_words(&["config", "profile1"]).unwrap() else {
            panic!()
        };
        assert_eq!(show_req.command, "config");
        assert_eq!(show_req.profile_name.as_deref(), Some("profile1"));
        assert_eq!(show_req.config_key, None);
        assert_eq!(show_req.config_value, None);

        let Action::Request(get_req, None) =
            parse_words(&["config", "profile1", "microg"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(get_req.command, "config");
        assert_eq!(get_req.profile_name.as_deref(), Some("profile1"));
        assert_eq!(get_req.config_key.as_deref(), Some("microg"));
        assert_eq!(get_req.config_value, None);

        let Action::Request(set_req, None) =
            parse_words(&["config", "profile1", "microg", "true"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(set_req.config_value.as_deref(), Some("true"));
        assert!(parse_words(&["config"]).is_err());
        assert!(parse_words(&["config", "profile1", "microg", "true", "extra"]).is_err());
    }

    #[test]
    fn start_parses_optional_debug_flag() {
        let Action::Request(default_req, None) = parse_words(&["start", "profile1"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(default_req.command, "start");
        assert_eq!(default_req.profile_name.as_deref(), Some("profile1"));
        assert!(!default_req.debug);

        let Action::Request(debug_req, None) =
            parse_words(&["start", "--debug", "profile1"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(debug_req.command, "start");
        assert_eq!(debug_req.profile_name.as_deref(), Some("profile1"));
        assert!(debug_req.debug);

        assert!(parse_words(&["prepare", "--debug", "profile1"]).is_err());
    }
}
