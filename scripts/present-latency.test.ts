import { expect, test } from "bun:test"
import { composerSendTime, singlePresentedFrame } from "./present-latency"

test("requires one frame arriving after the probe callback and its own display time", () => {
  const lines = [
    "D/SsalFrameLatency: frame 1 3 90 95 105 110",
    "D/SsalFrameLatency: frame 1 4 120 125 135 140",
    "D/SsalFrameLatency: present 1 4 150",
    "D/SsalFrameLatency: present 2 4 160",
  ]
  expect(singlePresentedFrame(lines, 100)).toEqual({
    key: "1 4", received: 120, draw: 125, swap: 135, submitted: 140, present: 150,
  })
  expect(singlePresentedFrame(lines, 80)).toBeNull()
  expect(singlePresentedFrame(lines.filter((line) => !line.endsWith("150")), 100)).toBeNull()
})

test("matches one Composer send by frame sequence and the tap's time window", () => {
  const log = [
    "SsalFrameLatency: guestFrame 4 95",
    "SsalFrameLatency: guestFrame 5 105",
    "SsalFrameLatency: guestFrame 4 110",
    "SsalFrameLatency: guestFrame 4 150",
  ].join("\r\n")
  expect(composerSendTime(log, "1 4", 100, 120)).toBe(110)
  expect(composerSendTime(log, "1 4", 100, 100)).toBeNull()
  expect(composerSendTime(log, "1 4", 100, 160)).toBeNull()
})
