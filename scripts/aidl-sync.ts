import { createHash, randomUUID } from "node:crypto"
import { lstat, mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises"
import { dirname, join, resolve } from "node:path"

type Source = {
  module?: string
  repository: string
  commit: string
  directory: string
  version?: number
  hash?: string
  previousHashes?: string[]
  imports?: string[]
  blobs: Record<string, string>
}

type Target = {
  source?: string
  checkBinding?: true
  files: string[]
  local?: Record<string, string>
  note?: string
}

type Lock = {
  format: 1
  sources: Record<string, Source>
  targets: Record<string, Target>
  bindings?: Record<string, string[]>
}

const objectPath = /^(?:[a-zA-Z0-9_][a-zA-Z0-9_.-]*\/)*[a-zA-Z0-9_][a-zA-Z0-9_.-]*$/
const aidlFile = /^[a-zA-Z_][a-zA-Z0-9_]*\.aidl$/
const sha1 = /^[0-9a-f]{40}$/

export function blobId(bytes: Uint8Array) {
  return createHash("sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex")
}

function localBlobId(bytes: Buffer) {
  // Git may check text files out as CRLF on Windows.
  return blobId(Buffer.from(bytes.toString("utf8").replaceAll("\r\n", "\n")))
}

export function bindingPins(rust: string) {
  const pins = /\.version\(\s*(\d+)\s*\)\s*\.hash\(\s*"([0-9a-f]{40})"\s*\)|&root\.join\("[a-z/]+"\),\s*(\d+)\s*,\s*"([0-9a-f]{40})"/g
  return Array.from(rust.matchAll(pins), ([, version, hash, argVersion, argHash]) =>
    `${version ?? argVersion}:${hash ?? argHash}`)
}

function validateLock(lock: Lock) {
  if (lock.format !== 1 || !lock.sources || !lock.targets || !Object.keys(lock.targets).length) {
    throw new Error("Unsupported aidl-lock.json")
  }

  for (const [name, source] of Object.entries(lock.sources)) {
    if (!objectPath.test(source.repository) || !sha1.test(source.commit) ||
        !objectPath.test(source.directory) || !source.blobs ||
        (source.version !== undefined && (!Number.isSafeInteger(source.version) || source.version < 1)) ||
        (source.hash !== undefined && !sha1.test(source.hash))) {
      throw new Error(`Invalid AIDL source: ${name}`)
    }
    for (const [file, blob] of Object.entries(source.blobs)) {
      if (!aidlFile.test(file) || !sha1.test(blob)) throw new Error(`Invalid blob: ${name}/${file}`)
    }
  }

  const seen = new Set<string>()
  for (const [directory, target] of Object.entries(lock.targets)) {
    if (!objectPath.test(directory) || !/^(services|tools)\//.test(directory) ||
        !Array.isArray(target.files) || (target.source && !Object.hasOwn(lock.sources, target.source))) {
      throw new Error(`Invalid AIDL target: ${directory}`)
    }
    const source = target.source ? lock.sources[target.source] : undefined
    for (const [file, blob] of Object.entries(target.local ?? {})) {
      if (!target.files.includes(file) || !sha1.test(blob)) throw new Error(`Invalid local AIDL: ${directory}/${file}`)
    }
    for (const file of target.files) {
      const key = `${directory}/${file}`.toLowerCase()
      if (!aidlFile.test(file) || seen.has(key) || !(target.local?.[file] ?? source?.blobs[file])) {
        throw new Error(`Invalid or unpinned AIDL: ${directory}/${file}`)
      }
      seen.add(key)
    }
  }

  for (const [path, pins] of Object.entries(lock.bindings ?? {})) {
    if (!/^services\/[a-z0-9-]+\/build\.rs$/.test(path) || !Array.isArray(pins) ||
        pins.some(pin => !/^[1-9]\d*:[0-9a-f]{40}$/.test(pin))) {
      throw new Error(`Invalid Rust binding pins: ${path}`)
    }
  }
}

async function statIfPresent(path: string) {
  return lstat(path).catch((error: NodeJS.ErrnoException) => {
    if (error.code !== "ENOENT") throw error
  })
}

async function checkDirectory(root: string, directory: string) {
  let path = root
  for (const part of directory.split("/")) {
    path = join(path, part)
    const stat = await statIfPresent(path)
    if (!stat) return false
    if (!stat.isDirectory()) throw new Error(`Expected a real directory: ${path}`)
  }
  return true
}

export async function runAidlSync(mode: "check" | "sync", root: string, download = fetch) {
  const lock = JSON.parse(await readFile(join(root, "aidl-lock.json"), "utf8")) as Lock
  validateLock(lock)
  const problems: string[] = []
  const pending: { path: string; url: string; expected: string }[] = []
  const differences: string[] = []
  let count = 0
  let localCount = 0

  const pinsByService = new Map<string, Set<string>>()
  for (const [path, expected] of Object.entries(lock.bindings ?? {})) {
    const actual = bindingPins(await readFile(join(root, path), "utf8"))
    if (JSON.stringify(actual) !== JSON.stringify(expected)) {
      problems.push(`Rust binding pins changed: ${path}\n  locked: ${expected.join(", ")}\n  found:  ${actual.join(", ")}`)
    }
    pinsByService.set(dirname(path), new Set(actual))
  }

  const versions = new Map<string, Map<string, number>>()
  for (const [directory, target] of Object.entries(lock.targets)) {
    if (!target.source) continue
    const source = lock.sources[target.source]
    const version = source.version
    if (version === undefined) continue
    const service = directory.split("/").slice(0, 2).join("/")
    const modules = versions.get(service) ?? new Map()
    modules.set(source.module ?? target.source, version)
    versions.set(service, modules)
  }

  for (const [directory, target] of Object.entries(lock.targets)) {
    const source = target.source ? lock.sources[target.source] : undefined
    const service = directory.split("/").slice(0, 2).join("/")
    if (target.note) differences.push(`${directory}: ${target.note}`)
    if (target.checkBinding && source?.version && source.hash) {
      const hashes = [source.hash, ...(source.previousHashes ?? [])]
      if (!hashes.some(hash => pinsByService.get(service)?.has(`${source.version}:${hash}`))) {
        differences.push(`${directory}: upstream V${source.version} hash ${source.hash} is absent from build.rs`)
      }
    }
    for (const dependency of source?.imports ?? []) {
      const parsed = /^(.+)-V(\d+)$/.exec(dependency)
      if (!parsed) continue
      const [, module, required] = parsed
      const actual = versions.get(service)?.get(module)
      if (actual !== undefined && actual !== Number(required)) {
        differences.push(`${directory}: upstream imports ${dependency}, local snapshot is V${actual}`)
      }
    }
    const dir = join(root, directory)
    if (await checkDirectory(root, directory)) {
      for (const file of await readdir(dir)) {
        if (file.toLowerCase().endsWith(".aidl") && !target.files.includes(file)) {
          problems.push(`Unlisted AIDL: ${directory}/${file}`)
        }
      }
    }
    for (const file of target.files) {
      count++
      const local = target.local?.[file]
      if (local) {
        localCount++
        if (source) differences.push(`Local variant: ${directory}/${file}`)
      }
      const path = join(dir, file)
      const stat = await statIfPresent(path)
      if (stat && !stat.isFile()) throw new Error(`Expected a regular file: ${directory}/${file}`)
      const expected = local ?? source?.blobs[file]
      const actual = stat ? localBlobId(await readFile(path)) : undefined
      if (actual === expected) continue

      if (mode === "sync" && !local && source && expected) {
        const url = `https://android.googlesource.com/${source.repository}/+/${source.commit}/${source.directory}/${file}?format=TEXT`
        pending.push({ path, url, expected })
      } else {
        problems.push(`${stat ? "Changed" : "Missing"} ${local ? "local" : "upstream"} AIDL: ${directory}/${file}`)
      }
    }
  }

  if (problems.length) throw new Error(problems.join("\n"))

  const fetched = new Map<string, { bytes: Buffer; expected: string }>()
  for (const { url, expected } of pending) {
    const cached = fetched.get(url)
    if (cached) {
      if (cached.expected !== expected) throw new Error(`Conflicting lock entries: ${url}`)
      continue
    }
    let response = await download(url, { redirect: "error", signal: AbortSignal.timeout(30_000) })
    for (const delay of [1000, 3000]) {
      if (response.status !== 429 && response.status < 500) break
      await response.body?.cancel()
      await Bun.sleep(delay)
      response = await download(url, { redirect: "error", signal: AbortSignal.timeout(30_000) })
    }
    if (!response.ok) throw new Error(`Gitiles HTTP ${response.status}: ${url}`)
    const bytes = Buffer.from(await response.text(), "base64")
    if (blobId(bytes) !== expected) throw new Error(`Git blob mismatch: ${url}`)
    fetched.set(url, { bytes, expected })
  }

  for (const { path, url } of pending) {
    await mkdir(dirname(path), { recursive: true })
    const temp = `${path}.${randomUUID()}.tmp`
    try {
      await writeFile(temp, fetched.get(url)!.bytes, { flag: "wx" })
      await rename(temp, path)
    } finally {
      await rm(temp, { force: true })
    }
  }
  return { count, localCount, differences, updated: pending.length }
}

if (import.meta.main) {
  const mode = Bun.argv[2]
  const strict = mode === "check" && Bun.argv[3] === "--strict"
  try {
    if ((Bun.argv.length !== 3 && !(strict && Bun.argv.length === 4)) || (mode !== "check" && mode !== "sync")) {
      throw new Error("Usage: bun scripts/aidl-sync.ts check [--strict] | sync")
    }
    const { count, localCount, differences, updated } = await runAidlSync(mode, resolve(import.meta.dir, ".."))
    console.log(`Checked ${count} AIDL files (${localCount} local), updated ${updated}.`)
    if (differences.length) console.log(`Known upstream differences (${differences.length}):\n${differences.join("\n")}`)
    if (strict && differences.length) process.exitCode = 1
  } catch (error) {
    console.error(error instanceof Error ? error.message : error)
    process.exitCode = 1
  }
}
