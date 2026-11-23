import { expect, test } from "bun:test"
import { summarize } from "./touch-latency"

test("joins rebased move times and excludes ambiguous or incomplete deliveries", () => {
  const host = `D/SsalTouchLatency: host 100 110 1000000
host 100 120 2000000
host 100 130 3000000
host 100 140 4000000
host 100 150 5000000
host 100 160 6000000
host 100 170 20000000`
  const injector = `SsalTouchLatency: inject 100 110 300 310 3000000 4000000 1
inject 100 120 300 320 5000000 8000000 1
inject 100 130 300 330 6000000 9000000 1
inject 100 140 300 340 7000000 9000000 0
inject 100 160 300 360 8000000 9000000 1
inject 100 170 300 370 10000000 11000000 1
inject 100 180 300 360 11000000 12000000 1`
  const guest = `guest 300 310 9000000
guest 300 320 7000000
guest 300 330 9000000
guest 300 330 9100000
guest 300 340 10000000
guest 300 360 13000000`

  expect(summarize(host, injector, guest)).toEqual({
    hostMoves: 7,
    guestMoves: 6,
    rejected: 1,
    invalidTiming: 1,
    hostToBinderStart: { samples: 5, p50_ms: 3, p95_ms: 3 },
    binderCall: { samples: 5, p50_ms: 2, p95_ms: 3 },
    hostToGuestCallback: { samples: 2, p50_ms: 5, p95_ms: 8 },
  })
})
