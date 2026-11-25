declare const ksu:
  { exec(command: string, options: string, callback: string): void } | undefined

const restart = document.querySelector<HTMLButtonElement>("#restart")!
const status = document.querySelector<HTMLElement>("#status")!
const grant = document.querySelector<HTMLButtonElement>("#surface-admin-grant")!
const revoke = document.querySelector<HTMLButtonElement>("#surface-admin-revoke")!
const adminStatus = document.querySelector<HTMLElement>("#surface-admin-status")!
const modulePath = "/data/adb/modules/ssal"
const callbacks = window as unknown as Record<string, unknown>
let callbackId = 0

function exec(command: string): Promise<string> {
  return new Promise((resolve, reject) => {
    if (typeof ksu === "undefined") {
      reject("KernelSU WebUI에서 열어 주세요.")
      return
    }
    const callback = `ssalExec${++callbackId}`
    const timeout = window.setTimeout(() => {
      delete callbacks[callback]
      reject("응답 시간이 초과되었습니다.")
    }, 30_000)
    callbacks[callback] = (code: number, stdout: string, stderr: string) => {
      window.clearTimeout(timeout)
      delete callbacks[callback]
      if (code === 0) resolve(stdout.trim())
      else reject(stderr.trim() || stdout.trim() || String(code))
    }
    try {
      ksu.exec(command, "{}", callback)
    } catch (error) {
      window.clearTimeout(timeout)
      delete callbacks[callback]
      reject(error)
    }
  })
}

async function updateRegistration(action: "status" | "grant" | "revoke") {
  restart.disabled = grant.disabled = revoke.disabled = true
  adminStatus.textContent = {
    status: "등록 상태 확인 중…",
    grant: "등록 중…",
    revoke: "해제 중…",
  }[action]
  try {
    const state = await exec(`${modulePath}/bin/ssal surface-admin ${action}`)
    switch (state) {
      case "registered":
        adminStatus.textContent = "현재 설치된 SsalSurface가 등록되어 있습니다."
        revoke.disabled = false
        break
      case "unregistered":
        adminStatus.textContent = "등록된 관리 앱이 없습니다."
        grant.disabled = false
        break
      case "registration-stale":
        adminStatus.textContent = "SsalSurface가 삭제되었거나 앱 서명이 변경되었습니다."
        grant.disabled = false
        revoke.disabled = false
        break
      default:
        throw new Error("알 수 없는 등록 상태")
    }
  } catch (error) {
    adminStatus.textContent = `관리 앱 ${action === "status" ? "조회" : action === "grant" ? "등록" : "해제"} 실패\n${error}`
    grant.disabled = revoke.disabled = typeof ksu === "undefined"
  } finally {
    restart.disabled = false
  }
}

grant.addEventListener("click", () => void updateRegistration("grant"))
revoke.addEventListener("click", () => void updateRegistration("revoke"))
restart.addEventListener("click", async () => {
  restart.disabled = grant.disabled = revoke.disabled = true
  status.textContent = "재시작 중…"
  try {
    await exec(`sh ${modulePath}/restart.sh`)
    status.textContent = "ssald가 실행 중입니다."
  } catch (error) {
    status.textContent = `재시작 실패\n${error}`
  }
  await updateRegistration("status")
})

void updateRegistration("status")
