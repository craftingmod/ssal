import { fileURLToPath } from "node:url"

const cwd = fileURLToPath(new URL("../android-app", import.meta.url))
const args = process.argv.slice(2)
const tasks = args.length > 0 ? args : [":app:assembleDebug"]
if (process.env.SSAL_SIGNING_KEYSTORE) tasks.push("--no-configuration-cache")
if (process.env.CI === "true") tasks.push("--info", "--stacktrace")
const command =
  process.platform === "win32"
    ? ["cmd.exe", "/c", "gradlew.bat", ...tasks]
    : ["bash", "./gradlew", ...tasks]

const child = Bun.spawn(command, {
  cwd,
  stdin: "inherit",
  stdout: "inherit",
  stderr: "inherit",
})
process.exit(await child.exited)
