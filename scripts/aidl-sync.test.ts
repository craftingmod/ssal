import { afterEach, expect, test } from "bun:test"
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { bindingPins, blobId, runAidlSync } from "./aidl-sync"

const roots: string[] = []
const target = "services/test/aidl/android/example"
const upstream = Buffer.from("package android.example;\ninterface IFoo {}\n")
const patched = Buffer.from("package android.example;\nparcelable Local {}\n")

async function fixture() {
  const root = await mkdtemp(join(tmpdir(), "ssal-aidl-"))
  roots.push(root)
  const dir = join(root, target)
  await mkdir(dir, { recursive: true })
  await writeFile(join(dir, "Local.aidl"), patched)
  await writeFile(join(root, "aidl-lock.json"), JSON.stringify({
    format: 1,
    sources: {
      foo: {
        repository: "platform/example",
        commit: "a".repeat(40),
        directory: "aidl_api/foo/1/android/example",
        blobs: { "IFoo.aidl": blobId(upstream) },
      },
    },
    targets: {
      [target]: {
        source: "foo",
        files: ["IFoo.aidl", "Local.aidl"],
        local: { "Local.aidl": blobId(patched) },
      },
    },
  }))
  return { root, dir }
}

afterEach(async () => {
  await Promise.all(roots.splice(0).map(root => rm(root, { recursive: true, force: true })))
})

test("checks offline and restores a missing file from the exact commit", async () => {
  const { root, dir } = await fixture()
  const download = (async (url: string) => {
    expect(url).toBe(`https://android.googlesource.com/platform/example/+/${"a".repeat(40)}/aidl_api/foo/1/android/example/IFoo.aidl?format=TEXT`)
    return new Response(upstream.toString("base64"))
  }) as typeof fetch
  await expect(runAidlSync("check", root, download)).rejects.toThrow("Missing upstream AIDL")
  expect((await runAidlSync("sync", root, download)).updated).toBe(1)
  expect(await readFile(join(dir, "Local.aidl"))).toEqual(patched)
  await writeFile(join(dir, "IFoo.aidl"), upstream.toString().replaceAll("\n", "\r\n"))
  expect((await runAidlSync("check", root)).count).toBe(2)
})

test("rejects incorrect downloads and protects recorded local changes", async () => {
  const { root, dir } = await fixture()
  const invalid = (async () => new Response(Buffer.from("wrong file").toString("base64"))) as unknown as typeof fetch
  await expect(runAidlSync("sync", root, invalid)).rejects.toThrow("Git blob mismatch")
  expect(await Bun.file(join(dir, "IFoo.aidl")).exists()).toBe(false)
  await writeFile(join(dir, "Local.aidl"), "unrecorded edit")
  await expect(runAidlSync("sync", root, invalid)).rejects.toThrow("Changed local AIDL")
  expect(await readFile(join(dir, "Local.aidl"), "utf8")).toBe("unrecorded edit")
})

test("reads the literal Rust binding pins used by the service build scripts", () => {
  const hash = "b".repeat(40)
  expect(bindingPins(`builder.version(2).hash("${hash}"); add_dir(builder, &root.join("android/hardware/common"), 1, "${hash}");`))
    .toEqual([`2:${hash}`, `1:${hash}`])
})
