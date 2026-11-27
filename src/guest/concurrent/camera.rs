use crate::guest::init::{binder_service::BinderService, Service};
use std::{io, path::Path, process::Stdio};

const HAL: &str = "android.hardware.camera.provider.ICameraProvider/internal/0";
pub(super) const VINTF: &str = r#"<manifest version="1.0" type="framework">
    <hal format="aidl">
        <name>android.hardware.camera.provider</name>
        <version>1</version>
        <fqname>ICameraProvider/internal/0</fqname>
    </hal>
</manifest>
"#;

pub(crate) const SERVICE: BinderService = BinderService {
    name: "virtual-camera",
    executable: "/run/ssal/ssal-virtual-camera",
    domain: "ssal_camera",
    exec_type: "ssal_camera_exec",
};

pub(in crate::guest) fn start(
    root: &Path,
    guest_binder: u64,
    guest_hwbinder: Option<u64>,
    input: Stdio,
) -> io::Result<Service> {
    let plan = ssal::guest_policy::runtime::load(root)?
        .ok_or_else(|| io::Error::other("Guest Camera SELinux policy missing"))?;
    let context = plan.context(SERVICE.domain, true)?;
    crate::diagnostics::selinux::require_guest_domain_mode(&plan, &context)?;

    let binder_str = guest_binder.to_string();
    let mut args = vec!["serve".to_owned(), binder_str, context.clone()];
    if let Some(hw) = guest_hwbinder {
        args.push(hw.to_string());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut service = Service::start_with_input(
        root,
        SERVICE.executable,
        &arg_refs,
        SERVICE.name,
        1047,
        None,
        &[],
        input,
    )?;
    service.wait_text(&format!("guest_binder_registered={HAL}"))?;
    println!(
        "GUEST_CAMERA_READY=PASS pid={} sid={context}",
        service.pid()
    );
    Ok(service)
}
