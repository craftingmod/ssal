const hostLine = /(?:^|\s)host (\d+) (\d+) (\d+)\s*$/
const injectLine = /(?:^|\s)inject (\d+) (\d+) (\d+) (\d+) (\d+) (\d+) ([01])\s*$/
const guestLine = /(?:^|\s)guest (\d+) (\d+) (\d+)\s*$/

function matches(log: string, pattern: RegExp): number[][] {
  return log.split(/\r?\n/).flatMap((line) => {
    const match = line.match(pattern)
    return match ? [match.slice(1).map(Number)] : []
  })
}

function uniqueByTime(rows: number[][]) {
  const index = new Map<string, number[] | null>()
  for (const row of rows) {
    const key = `${row[0]}:${row[1]}`
    // Android's packet and app timestamps have millisecond resolution.
    index.set(key, index.has(key) ? null : row)
  }
  return index
}

function percentiles(samples: number[]) {
  samples.sort((a, b) => a - b)
  return {
    samples: samples.length,
    p50_ms: samples.length ? samples[Math.ceil(samples.length * 0.50) - 1] / 1e6 : null,
    p95_ms: samples.length ? samples[Math.ceil(samples.length * 0.95) - 1] / 1e6 : null,
  }
}

export function summarize(hostLog: string, injectorLog: string, guestLog: string) {
  const hostRows = matches(hostLog, hostLine)
  const guestRows = matches(guestLog, guestLine)
  const injectRows = matches(injectorLog, injectLine)
  const injector = uniqueByTime(injectRows)
  const injectedGuestTimes = uniqueByTime(injectRows.filter((row) => row[6] === 1).map((row) => row.slice(2, 4)))
  const guest = uniqueByTime(guestRows)
  const beforeInjection = []
  const binder = []
  const endToEnd = []
  let rejected = 0
  let invalidTiming = 0

  for (const [key, host] of uniqueByTime(hostRows)) {
    const inject = injector.get(key)
    if (!host || !inject) continue

    const receivedNs = host[2]
    const [, , guestDown, guestEvent, startNs, endNs, accepted] = inject
    if (startNs < receivedNs || endNs < startNs) {
      invalidTiming++
      continue
    }
    beforeInjection.push(startNs - receivedNs)
    binder.push(endNs - startNs)
    if (!accepted) {
      rejected++
      continue
    }
    const guestKey = `${guestDown}:${guestEvent}`
    const delivered = guest.get(guestKey)
    if (!injectedGuestTimes.get(guestKey) || !delivered) continue

    const callbackNs = delivered[2]
    if (callbackNs < startNs) {
      invalidTiming++
      continue
    }
    endToEnd.push(callbackNs - receivedNs)
  }

  return {
    hostMoves: hostRows.length,
    guestMoves: guestRows.length,
    rejected,
    invalidTiming,
    hostToBinderStart: percentiles(beforeInjection),
    binderCall: percentiles(binder),
    hostToGuestCallback: percentiles(endToEnd),
  }
}

if (import.meta.main) {
  const paths = process.argv.slice(2)
  if (paths.length !== 3) {
    console.error("Usage: bun scripts/touch-latency.ts <host-log> <ssal-log> <guest-probe-file>")
    process.exit(2)
  }
  const [host, injector, guest] = await Promise.all(paths.map((path) => Bun.file(path).text()))
  const report = summarize(host, injector, guest)
  console.log(JSON.stringify(report, null, 2))
  if (!report.hostToGuestCallback.samples) {
    console.error("No complete touch samples matched across Host, injector, and Guest.")
    process.exitCode = 1
  }
}
