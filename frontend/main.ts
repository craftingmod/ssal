import { appIdentity, enrichPackages, openAppPicker, validPackageName, type InstalledPackage } from "./app-picker"

interface ManagerSelection {
  state: "registered" | "unregistered" | "registration-stale"
  package_name: string | null
}

const restart = document.querySelector<HTMLButtonElement>("#restart")!
const status = document.querySelector<HTMLElement>("#status")!
const choose = document.querySelector<HTMLButtonElement>("#surface-admin-grant")!
const revoke = document.querySelector<HTMLButtonElement>("#surface-admin-revoke")!
const adminStatus = document.querySelector<HTMLElement>("#surface-admin-status")!
const currentApp = document.querySelector<HTMLElement>("#surface-admin-app")!
const relayStatus = document.querySelector<HTMLElement>("#relay-status")!

const modulePath = "/data/adb/modules/ssal"
const cli = modulePath + "/bin/ssal"
const callbacks = window as unknown as Record<string, unknown>
let callbackId = 0
let selection: ManagerSelection | null = null
let installedPackages: InstalledPackage[] = []
let busy = true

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

function renderSelection() {
  const name = selection?.package_name
  const installed = installedPackages.find((app) => app.package_name === name)
  currentApp.hidden = !name
  currentApp.replaceChildren(...(name ? [appIdentity(name, installed?.label)] : []))
  choose.textContent = name ? "앱 변경" : "앱 선택"
  choose.disabled = busy || typeof ksu === "undefined"
  revoke.disabled = busy || !name
  restart.disabled = busy || typeof ksu === "undefined"
}

async function refreshSelection() {
  selection = JSON.parse(await exec(cli + " surface-admin selection")) as ManagerSelection
  adminStatus.textContent = {
    registered: "이 앱에 SSAL 릴레이 연결이 허용됩니다.",
    unregistered: "등록된 관리자 앱이 없습니다.",
    "registration-stale": "등록된 앱을 확인할 수 없습니다. 앱을 다시 선택해 주세요.",
  }[selection.state]
}

async function refreshRelayStatus() {
  try {
    const { running } = JSON.parse(await exec(cli + " relay status")) as { running: boolean }
    relayStatus.textContent = running ? "릴레이 실행 중" : "릴레이 중지됨"
  } catch (error) {
    relayStatus.textContent = "릴레이 상태 조회 실패\n" + error
  }
}

async function loadApps() {
  const apps = JSON.parse(await exec(cli + " relay list-installed")) as InstalledPackage[]
  const uidCounts = new Map<number, number>()
  for (const { uid } of apps) uidCounts.set(uid, (uidCounts.get(uid) ?? 0) + 1)
  installedPackages = apps.filter(({ package_name, uid }) => uid >= 10000 && uid < 20000
    && uidCounts.get(uid) === 1 && validPackageName(package_name))
  enrichPackages(installedPackages)
}

async function updateSelection(action: "status" | "grant" | "revoke", packageName?: string) {
  busy = true
  renderSelection()
  adminStatus.textContent = action === "status" ? "등록 상태 확인 중…" : "관리자 앱 설정 저장 중…"
  try {
    if (action === "grant" && packageName && validPackageName(packageName)) {
      await exec(cli + " surface-admin grant " + packageName)
      selection = { state: "registered", package_name: packageName }
      try {
        await exec(cli + " allow " + packageName)
      } catch (error) {
        adminStatus.textContent = "관리자 앱은 등록됐지만 화면 연결 허용에 실패했습니다. 같은 앱을 다시 선택해 주세요.\n" + error
        return
      }
    } else if (action === "revoke") {
      await exec(cli + " surface-admin revoke")
    }
    await refreshSelection()
    if (action === "grant" && selection?.state === "registered" && selection.package_name === packageName) {
      adminStatus.textContent = "이 앱에 SSAL 릴레이와 화면 연결이 허용됩니다."
    }
  } catch (error) {
    adminStatus.textContent = "관리자 앱 설정 " + (action === "status" ? "조회" : "저장") + " 실패\n" + error
  } finally {
    busy = false
    renderSelection()
  }
}

choose.addEventListener("click", async () => {
  busy = true
  renderSelection()
  try {
    await loadApps()
    openAppPicker(
      installedPackages,
      selection?.state === "registered" ? selection.package_name : null,
      (name) => void updateSelection("grant", name),
    )
  } catch (error) {
    adminStatus.textContent = "설치된 앱 목록 조회 실패\n" + error
  } finally {
    busy = false
    renderSelection()
  }
})
revoke.addEventListener("click", () => void updateSelection("revoke"))
restart.addEventListener("click", async () => {
  busy = true
  renderSelection()
  status.hidden = false
  status.textContent = "재시작 중…"
  try {
    await exec("sh " + modulePath + "/restart.sh")
    status.textContent = "관리 데몬을 다시 시작했습니다."
  } catch (error) {
    status.textContent = "재시작 실패\n" + error
  }
  await Promise.all([updateSelection("status"), refreshRelayStatus()])
})

void updateSelection("status")
void refreshRelayStatus()
void loadApps().then(renderSelection, () => {})
