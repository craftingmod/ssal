declare const ksu:
  { exec(command: string, options: string, callback: string): void } | undefined

interface RelayApp {
  package_name: string
  uid: number
  data_dir: string
  camera_socket: string
  mic_socket: string
  cli_socket: string
}

interface RelayStatus {
  running: boolean
  pid: number | null
  allowed: RelayApp[]
}

interface InstalledPackage {
  package_name: string
  uid: number
  data_dir: string
  is_system: boolean
}

const restart = document.querySelector<HTMLButtonElement>("#restart")!
const status = document.querySelector<HTMLElement>("#status")!
const grant = document.querySelector<HTMLButtonElement>("#surface-admin-grant")!
const revoke = document.querySelector<HTMLButtonElement>("#surface-admin-revoke")!
const adminStatus = document.querySelector<HTMLElement>("#surface-admin-status")!
const relayStatus = document.querySelector<HTMLElement>("#relay-status")!
const relayAllowedList = document.querySelector<HTMLUListElement>("#relay-allowed-list")!
const relaySearch = document.querySelector<HTMLInputElement>("#relay-search")!
const relayShowSystem = document.querySelector<HTMLInputElement>("#relay-show-system")!
const relayAppSelect = document.querySelector<HTMLSelectElement>("#relay-app-select")!
const relayAllowBtn = document.querySelector<HTMLButtonElement>("#relay-allow")!
const relayRefreshBtn = document.querySelector<HTMLButtonElement>("#relay-refresh")!

const modulePath = "/data/adb/modules/ssal"
const callbacks = window as unknown as Record<string, unknown>
let callbackId = 0
let installedPackages: InstalledPackage[] = []
let allowedPackages = new Set<string>()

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

function validPackageName(name: string): boolean {
  return /^[A-Za-z0-9_.-]+$/.test(name) && name.includes(".") && !name.includes("..")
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

function renderAllowedApps(apps: RelayApp[]) {
  allowedPackages = new Set(apps.map((app) => app.package_name))
  relayAllowedList.replaceChildren()
  if (apps.length === 0) {
    const empty = document.createElement("li")
    empty.textContent = "현재 허용된 릴레이 앱이 없습니다."
    relayAllowedList.appendChild(empty)
    return
  }
  for (const app of apps) {
    const li = document.createElement("li")
    const meta = document.createElement("div")
    meta.className = "app-meta"
    const name = document.createElement("strong")
    name.textContent = app.package_name
    const uid = document.createElement("span")
    uid.className = "app-uid"
    uid.textContent = `UID ${app.uid}`
    meta.append(name, uid)

    const removeBtn = document.createElement("button")
    removeBtn.className = "danger"
    removeBtn.textContent = "해제"
    removeBtn.addEventListener("click", () => void revokeRelayApp(app.package_name))
    li.append(meta, removeBtn)
    relayAllowedList.appendChild(li)
  }
}

function renderPackageSelector() {
  const query = relaySearch.value.trim().toLowerCase()
  const includeSystem = relayShowSystem.checked
  const previous = relayAppSelect.value
  const filtered = installedPackages.filter((pkg) => {
    if (!includeSystem && pkg.is_system) return false
    if (query && !pkg.package_name.toLowerCase().includes(query)) return false
    return true
  })

  relayAppSelect.replaceChildren()
  for (const pkg of filtered) {
    const option = document.createElement("option")
    option.value = pkg.package_name
    const suffix = allowedPackages.has(pkg.package_name) ? " [허용됨]" : ""
    option.textContent = `${pkg.package_name} (uid ${pkg.uid})${suffix}`
    relayAppSelect.appendChild(option)
  }
  if (previous && filtered.some((p) => p.package_name === previous)) {
    relayAppSelect.value = previous
  } else if (filtered.length > 0) {
    relayAppSelect.selectedIndex = 0
  }
  relayAllowBtn.disabled = filtered.length === 0 || typeof ksu === "undefined"
}

async function refreshRelayStatus() {
  relayStatus.textContent = "릴레이 상태 확인 중…"
  try {
    const raw = await exec(`${modulePath}/bin/ssal relay status`)
    const data = JSON.parse(raw) as RelayStatus
    relayStatus.textContent = data.running
      ? `ssal-relayd 실행 중 (PID ${data.pid ?? "?"}) · 허용 앱 ${data.allowed.length}개`
      : `ssal-relayd 중지됨 · 허용 앱 ${data.allowed.length}개`
    renderAllowedApps(data.allowed)
    renderPackageSelector()
  } catch (error) {
    relayStatus.textContent = `릴레이 상태 조회 실패\n${error}`
  }
}

async function refreshInstalledPackages() {
  relayRefreshBtn.disabled = true
  try {
    const raw = await exec(`${modulePath}/bin/ssal relay list-installed`)
    installedPackages = JSON.parse(raw) as InstalledPackage[]
    renderPackageSelector()
  } catch (error) {
    relayStatus.textContent = `설치된 앱 목록 조회 실패\n${error}`
  } finally {
    relayRefreshBtn.disabled = typeof ksu === "undefined"
  }
}

async function allowSelectedRelayApp() {
  const pkg = relayAppSelect.value
  if (!pkg || !validPackageName(pkg)) return
  relayAllowBtn.disabled = true
  try {
    await exec(`${modulePath}/bin/ssal relay allow ${pkg}`)
    await refreshRelayStatus()
  } catch (error) {
    relayStatus.textContent = `릴레이 앱 허용 실패\n${error}`
  } finally {
    renderPackageSelector()
  }
}

async function revokeRelayApp(pkg: string) {
  if (!validPackageName(pkg)) return
  try {
    await exec(`${modulePath}/bin/ssal relay revoke ${pkg}`)
    await refreshRelayStatus()
  } catch (error) {
    relayStatus.textContent = `릴레이 앱 해제 실패\n${error}`
  }
}

grant.addEventListener("click", () => void updateRegistration("grant"))
revoke.addEventListener("click", () => void updateRegistration("revoke"))
relaySearch.addEventListener("input", () => renderPackageSelector())
relayShowSystem.addEventListener("change", () => renderPackageSelector())
relayAllowBtn.addEventListener("click", () => void allowSelectedRelayApp())
relayRefreshBtn.addEventListener("click", () => {
  void refreshRelayStatus()
  void refreshInstalledPackages()
})
restart.addEventListener("click", async () => {
  restart.disabled = grant.disabled = revoke.disabled = true
  status.textContent = "재시작 중…"
  try {
    await exec(`sh ${modulePath}/restart.sh`)
    status.textContent = "ssald 및 ssal-relayd가 실행 중입니다."
  } catch (error) {
    status.textContent = `재시작 실패\n${error}`
  }
  await updateRegistration("status")
  await refreshRelayStatus()
})

void updateRegistration("status")
void refreshRelayStatus()
void refreshInstalledPackages()
