import { existsSync } from "node:fs"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("..", import.meta.url))
const raw = ["bun", "run", "build:raw", ...process.argv.slice(2)]

async function run(command: string[]) {
  const child = Bun.spawn(command, { cwd: root, stdin: "inherit", stdout: "inherit", stderr: "inherit" })
  const code = await child.exited
  if (code !== 0) process.exit(code)
}

switch (process.platform) {
  case "win32":
    await run(["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "scripts/setup-builder.ps1", "-Start"])
    await run(["wslc", "exec", "--workdir", "/src", "ssal-builder", ...raw])
    break
  case "linux":
    if (existsSync("/.dockerenv")) {
      await run(raw)
    } else {
      await run([
        "docker", "run", "--rm", "--mount", `type=bind,source=${root},target=/src`, "--workdir", "/src",
        "ghcr.io/craftingmod/ssal-builder:v0.1.0", ...raw,
      ])
    }
    break
  default:
    throw new Error(`Unsupported build platform: ${process.platform}; use Windows with WSLc or Linux with Docker`)
}
