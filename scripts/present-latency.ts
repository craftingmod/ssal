import { mkdir } from "node:fs/promises"
import { join } from "node:path"

type Color = "red" | "blue"

export function singlePresentedFrame(lines: string[], guestNs: number) {
  const frames = lines.flatMap((line) => {
    const frame = line.match(/: frame (\d+ \d+) (\d+) (\d+) (\d+) (\d+)$/)
    return frame && Number(frame[2]) >= guestNs ? [frame] : []
  })
  if (frames.length !== 1) return null

  const [, key, received, draw, swap, submitted] = frames[0]
  const present = lines.flatMap((line) => {
    const stamp = line.match(/: present (\d+ \d+) (-?\d+)$/)
    return stamp?.[1] === key ? [Number(stamp[2])] : []
  })
  if (present.length !== 1 || present[0] < Number(swap)) return null
  return { key, received: Number(received), draw: Number(draw), swap: Number(swap),
    submitted: Number(submitted), present: present[0] }
}

export function composerSendTime(log: string, frameKey: string, guestNs: number, receivedNs: number) {
  const seq = frameKey.split(" ")[1]
  const times = [...log.matchAll(/^SsalFrameLatency: guestFrame (\d+) (\d+)\r?$/gm)]
    .filter((row) => row[1] === seq)
    .map((row) => Number(row[2]))
    .filter((ns) => guestNs <= ns && ns <= receivedNs)
  return times.length === 1 ? times[0] : null
}

if (import.meta.main) {
  const [host, guest, destination] = process.argv.slice(2)
  if (!host || !guest || !destination) {
    throw new Error("Usage: bun scripts/present-latency.ts <host-serial> <guest-serial> <output-dir>")
  }
  const device = (serial: string, ...args: string[]) => {
    const result = Bun.spawnSync(["adb", "-s", serial, ...args])
    if (result.exitCode !== 0) throw new Error(new TextDecoder().decode(result.stderr))
    return result.stdout
  }
  const read = (serial: string, ...args: string[]) => new TextDecoder().decode(device(serial, ...args))
  const mark = (text: string) => device(host, "shell", `log -p d -t SsalFrameLatency '${text}'`)
  const getScreen = () => {
    const bytes = Bun.gunzipSync(device(host, "exec-out", "screencap | gzip -1"))
    const header = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
    const width = header.getUint32(0, true), height = header.getUint32(4, true)
    const offset = bytes.length - width * height * 4
    if (header.getUint32(8, true) !== 1 || ![12, 16].includes(offset)) {
      throw new Error("Expected raw RGBA8888 screencap")
    }
    const x = Math.floor(width / 2), y = Math.floor(height / 2)
    const center = offset + (y * width + x) * 4
    const [r, g, b] = bytes.subarray(center, center + 3)
    const color: Color | null = r > 220 && g < 35 && b < 35 ? "red" :
      b > 220 && g < 35 && r < 35 ? "blue" : null
    return { x, y, color, rgb: [r, g, b] }
  }

  const run = crypto.randomUUID()
  const pid = read(host, "shell", `su -c 'pidof ssal-input-injector'`).trim()
  const user = read(guest, "shell", "cmd activity get-current-user").trim()
  if (!/^\d+$/.test(pid) || !/^\d+$/.test(user)) throw new Error("Expected one running Guest injector")
  const initial = getScreen()
  if (initial.color !== "blue") throw new Error("Open the Guest color probe and wait for the blue frame")

  await mkdir(destination, { recursive: true })
  const screens = []
  // shortcut: one isolated tap at a time, use frame content identifiers for continuous input.
  for (let i = 0; i < 24; i++) {
    mark(`${run} ${i} begin`)
    device(host, "shell", "input", "touchscreen", "tap", String(initial.x), String(initial.y))
    await Bun.sleep(100)
    screens.push(getScreen())
    mark(`${run} ${i} end`)
  }

  const hostLog = read(host, "logcat", "-d", "-v", "brief", "SsalFrameLatency:D", "*:S")
  const probeLog = read(host, "shell", `su -c 'cat /proc/${pid}/root/data/user/${user}/alyac.android.ssalsurface/files/touch-latency.txt'`)
  const composerLog = read(host, "shell",
    `su -c 'set -o pipefail; /data/adb/modules/ssal/bin/ssal logcat -d | awk "/^SsalFrameLatency: guestFrame /"'`)
  await Promise.all([
    Bun.write(join(destination, "host.txt"), hostLog),
    Bun.write(join(destination, "guest.txt"), probeLog),
    Bun.write(join(destination, "composer.txt"), composerLog),
    Bun.write(join(destination, "colors.json"), JSON.stringify({ initial, screens }, null, 2)),
  ])

  const lines = hostLog.split(/\r?\n/)
  const intervals = screens.map((_, i) => {
    const begin = lines.findIndex((line) => line.endsWith(`${run} ${i} begin`))
    const end = lines.findIndex((line) => line.endsWith(`${run} ${i} end`))
    const interval = lines.slice(begin + 1, end)
    const times = interval.flatMap((line) => {
      const match = line.match(/: hostTap (\d+)$/)
      return match ? [Number(match[1])] : []
    })
    if (begin < 0 || end <= begin || times.length !== 1) throw new Error(`Missing Host tap ${i + 1}`)
    return { interval, hostNs: times[0] }
  })
  const taps = [...probeLog.matchAll(/^guestTap (\d+) (red|blue)\r?$/gm)]
  const results = intervals.map(({ interval, hostNs }, i) => {
    const nextHost = intervals[i + 1]?.hostNs ?? Infinity
    const candidates = taps.filter((tap) => Number(tap[1]) >= hostNs && Number(tap[1]) < nextHost)
    const tap = i + 1
    const expected = i % 2 === 0 ? "red" : "blue"
    if (candidates.length !== 1 || candidates[0][2] !== expected || screens[i].color !== expected) {
      return { tap, excluded: "Guest tap or screenshot did not match the expected color" }
    }
    const guestNs = Number(candidates[0][1])
    const frame = singlePresentedFrame(interval, guestNs)
    if (!frame) return { tap, excluded: "No unique frame with a display timestamp" }
    const composerSendNs = composerSendTime(composerLog, frame.key, guestNs, frame.received)
    return { tap, hostNs, guestNs, composerSendNs, ...frame }
  })

  const samples = results.filter((result) => "present" in result)
  const composerSamples = samples.filter((sample) => sample.composerSendNs != null)
  const percentiles = (elapsed: number[]) => {
    elapsed.sort((a, b) => a - b)
    return Object.fromEntries([0.5, 0.95].map((p) => [`p${p * 100}_ms`,
      elapsed.length ? elapsed[Math.ceil(p * elapsed.length) - 1] / 1e6 : null]))
  }
  const report = {
    samples: samples.length,
    composerSamples: composerSamples.length,
    taps: results.length,
    hostToGuest: percentiles(samples.map((r) => r.guestNs - r.hostNs)),
    guestToFrameArrival: percentiles(samples.map((r) => r.received - r.guestNs)),
    guestToComposerSend: percentiles(composerSamples.map((r) => r.composerSendNs! - r.guestNs)),
    composerSendToFrameArrival: percentiles(composerSamples.map((r) => r.received - r.composerSendNs!)),
    frameArrivalToDraw: percentiles(samples.map((r) => r.draw - r.received)),
    frameArrivalToSwap: percentiles(samples.map((r) => r.swap - r.received)),
    swapToDisplay: percentiles(samples.map((r) => r.present - r.swap)),
    hostToDisplay: percentiles(samples.map((r) => r.present - r.hostNs)),
  }
  await Bun.write(join(destination, "results.json"), JSON.stringify({ ...report, results }, null, 2))
  console.log(JSON.stringify(report, null, 2))
  if (samples.length && !composerSamples.length) {
    console.error("No Guest Composer send timestamps matched. Check the running Composer build and Guest log.tag.SsalFrameLatency.")
  }
  if (!samples.length) process.exitCode = 1
}
