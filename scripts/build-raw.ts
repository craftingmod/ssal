const surfaceTasks = process.argv.slice(2)
const release = surfaceTasks.includes(":app:assembleRelease")
if (release && (!process.env.SSAL_SIGNING_KEYSTORE || !process.env.SSAL_SIGNING_STORE_PASSWORD)) {
  throw new Error("Release builds require SSAL_SIGNING_KEYSTORE and SSAL_SIGNING_STORE_PASSWORD.")
}

const commands = [
  ["install", "--frozen-lockfile"],
  ["run", "build:src"],
  ["run", "build:services"],
  ["run", "build:native"],
  ["run", "build:web"],
  ["run", "build:surface-app", release ? ":guest-app:assembleRelease" : ":guest-app:assembleDebug"],
  ["run", "package", release ? "release" : "debug"],
  ["run", "build:surface-app", ...surfaceTasks],
]

for (const args of commands) {
  const child = Bun.spawn(["bun", ...args], { stdin: "inherit", stdout: "inherit", stderr: "inherit" })
  const code = await child.exited
  if (code !== 0) process.exit(code)
}
