import { readFile, readdir, writeFile, rename } from "node:fs/promises"
import { join } from "node:path"
import AdmZip from "adm-zip"
import { existsSync } from "node:fs"
import { createHash } from "node:crypto"

const variant = process.argv[2] ?? "debug"
if (variant !== "debug" && variant !== "release") throw new Error(`Unsupported Guest APK variant: ${variant}`)

// Keep ZIP metadata deterministic, including the Unix executable permissions.
const entries: { name: string; path: string; mode: number }[] = [
  ...[
    "module.prop",
    "sepolicy.rule",
    "skip_mount",
    "boot-completed.sh",
    "post-fs-data.sh",
    "customize.sh",
    "uninstall.sh",
    "restart.sh",
  ].map((name) => ({
    name,
    path: `module/${name}`,
    mode: name.endsWith(".sh") ? 0o100755 : 0o100644,
  })),
  // Preserve the installed paths for the existing Concurrent Mode profiles.
  ...["mounts", "services"].map((kind) => ({
    name: `profiles/${kind}/initial.json`,
    path: `module/profiles/concurrent/${kind}/initial.json`,
    mode: 0o100644,
  })),
  ...[
    "ssal",
    "ssald",
    "ssal-relayd",
    "ssal-sepolicy",
    "ssal-selinux-identity",
    "ssal-enforcing-binder",
    "ssal-property-service",
    "ssal-lmkd",
    "ssal-vold",
    "ssal-fuse",
    "ssal-netd",
    "ssal-virtual-audio",
    "ssal-audio-host",
    "ssal-thermal",
    "ssal-sensors",
    "ssal-sensor-host",
    "ssal-vibrator",
    "ssal-bluetooth-manager",
    "ssal-hwbinder-probe.sh",
    "ssal-apexservice",
    "ssal-system-suspend",
    "ssal-health",
    "ssal-gatekeeper",
    "ssal-keymint",
    "ssal-virtual-composer",
    "ssal-virtual-camera",
    "ssal-context-map.so",
    "ssal-netd-client.so",
    "ssal-binder-ipc",
    "ssal-phase2-log.so",
    "ssal-zygote-diag.so",
    "ssal-zygote-fd-reopen.so",
    "ssal-zygote-selinux-noop.so",
    "ssal-selinux-startup-probe",
    "fork-probe.jar",
    "input-injector.jar",
    "wifi-agent.jar",
    "notification-agent.jar",
    "app-agent.jar",
    "libssal_app_frames.so",
    "surface-signers.jar",
  ].map((name) => ({
    name: `bin/${name}`,
    path: `out/bin/${name}`,
    mode: name.endsWith(".so") || name.endsWith(".jar") ? 0o100644 : 0o100755,
  })),
  {
    name: "bin/ssal-guest.apk",
    path: `android-app/guest-app/build/outputs/apk/${variant}/guest-app-${variant}.apk`,
    mode: 0o100644,
  },
]
for (let i = entries.length - 1; i >= 0; i--) {
  if (entries[i].name !== "bin/surface-signers.jar" && entries[i].name.endsWith(".jar") && !existsSync(entries[i].path)) {
    console.warn(`Skipping optional ${entries[i].path} (run its scripts/build-rust/*.ps1 to include it)`)
    entries.splice(i, 1)
  }
}
if (existsSync("out/bin/ssal-binder-probe") || existsSync("out/bin/ssal-binder-probe.json")) {
  const manifest = JSON.parse(await readFile("out/bin/ssal-binder-probe.json", "utf8"))
  for (const [key, path] of [
    ["helper_sha256", "out/bin/ssal-binder-probe"],
    ["source_sha256", "native/binder-probe/main.cpp"],
    ["build_script_sha256", "scripts/build-rust/build-binder-probe.sh"],
    ["phase2_apk_sha256", "out/bin/ssal-phase2.apk"],
    ["art_exec_proc_sha256", "out/bin/ssal-art-exec-proc"],
    ["art_exec_proc_source_sha256", "src/bin/ssal-art-exec-proc.rs"],
    ["phase2_log_sha256", "out/bin/ssal-phase2-log.so"],
    ["phase2_log_source_sha256", "native/binder-probe/log-to-stderr.c"],
    ["phase2_apk_source_sha256", "scripts/make-phase2-apk.py"],
  ] as const) {
    const digest = createHash("sha256").update(await readFile(path)).digest("hex")
    if (manifest[key] !== digest) throw new Error(`Stale Binder helper: ${path}; rebuild before packaging`)
  }
  if (manifest.header_revision !== "android-16.0.0_r2") throw new Error("Unsupported Binder helper header revision")
  entries.push(
    { name: "bin/ssal-binder-probe", path: "out/bin/ssal-binder-probe", mode: 0o100755 },
    { name: "bin/ssal-binder-probe.json", path: "out/bin/ssal-binder-probe.json", mode: 0o100644 },
    { name: "bin/ssal-phase2.apk", path: "out/bin/ssal-phase2.apk", mode: 0o100644 },
    { name: "bin/ssal-art-exec-proc", path: "out/bin/ssal-art-exec-proc", mode: 0o100755 },
    { name: "bin/ssal-phase2-log.so", path: "out/bin/ssal-phase2-log.so", mode: 0o100644 },
    { name: "NOTICE.binder-probe", path: "native/binder-probe/NOTICE", mode: 0o100644 },
    { name: "LICENSE.binder-probe", path: "native/binder-probe/LICENSE.apache-2.0", mode: 0o100644 },
  )
}
if (existsSync("out/bin/ssal-hwbinder-probe")) {
  entries.push({
    name: "bin/ssal-hwbinder-probe",
    path: "out/bin/ssal-hwbinder-probe",
    mode: 0o100755,
  })
}
async function addWeb(dir: string, prefix = "webroot"): Promise<void> {
  for (const entry of (await readdir(dir, { withFileTypes: true })).sort(
    (a, b) => a.name.localeCompare(b.name),
  )) {
    const name = `${prefix}/${entry.name}`
    if (entry.isDirectory()) await addWeb(join(dir, entry.name), name)
    else if (entry.isFile())
      entries.push({ name, path: join(dir, entry.name), mode: 0o100644 })
    else throw new Error(`Unsupported webroot entry: ${name}`)
  }
}
await addWeb("out/webroot")
if (!entries.some((entry) => entry.name === "webroot/index.html"))
  throw new Error("Missing webroot/index.html")
const zip = new AdmZip()
for (const entry of entries) {
  const member = zip.addFile(
    entry.name,
    await readFile(entry.path),
    "",
    entry.mode,
  )
  member.header.made = 0x0314
  member.header.time = new Date(2020, 0, 1)
}
await writeFile("out/ssal-module.tmp", zip.toBuffer())
await rename("out/ssal-module.tmp", "out/ssal-module.zip")
console.log("out/ssal-module.zip")
