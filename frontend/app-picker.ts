interface PackageInfoBridge {
  getPackagesInfo?(packages: string): string
}

declare global {
  const ksu: (PackageInfoBridge & {
    exec(command: string, options: string, callback: string): void
    pm?(): PackageInfoBridge
  }) | undefined
}

export interface InstalledPackage {
  package_name: string
  uid: number
  is_system: boolean
  label?: string
}

interface PackageInfo {
  packageName: string
  uid: number
  appLabel?: string
  isSystem?: boolean
}

export function enrichPackages(apps: InstalledPackage[]) {
  if (typeof ksu === "undefined") return
  const names = JSON.stringify(apps.map((app) => app.package_name))
  try {
    const data = ksu.pm?.()?.getPackagesInfo?.(names) ?? ksu.getPackagesInfo?.(names)
    if (!data) return
    const info = new Map((JSON.parse(data) as PackageInfo[])
      .map((app) => [`${app.packageName}:${app.uid}`, app]))
    for (const app of apps) {
      const details = info.get(`${app.package_name}:${app.uid}`)
      app.label = details?.appLabel?.trim() || undefined
      app.is_system = details?.isSystem ?? app.is_system
    }
  } catch (error) {
    console.warn("Could not load KernelSU package metadata", error)
  }
}

export function validPackageName(name: string): boolean {
  return name.length <= 128 && /^[A-Za-z0-9_][A-Za-z0-9_.-]*[A-Za-z0-9_-]$/.test(name)
    && name.includes(".") && !name.includes("..")
}

export function appIdentity(packageName: string, label = packageName): HTMLElement {
  const identity = document.createElement("span")
  identity.className = "app-identity"
  const icon = document.createElement("span")
  icon.className = "app-icon"
  icon.setAttribute("aria-hidden", "true")
  icon.textContent = label.charAt(0).toLocaleUpperCase()
  if (validPackageName(packageName)) {
    const img = document.createElement("img")
    img.alt = ""
    img.loading = "lazy"
    img.addEventListener("error", () => img.remove(), { once: true })
    img.src = `ksu://icon/${packageName}`
    icon.append(img)
  }
  const meta = document.createElement("span")
  meta.className = "app-meta"
  const name = document.createElement("strong")
  name.textContent = label
  meta.append(name)
  if (label !== packageName) {
    const packageId = document.createElement("span")
    packageId.className = "app-package"
    packageId.textContent = packageName
    meta.append(packageId)
  }
  identity.append(icon, meta)
  return identity
}

const dialog = document.querySelector<HTMLDialogElement>("#app-picker")!
const form = document.querySelector<HTMLFormElement>("#picker-form")!
const search = document.querySelector<HTMLInputElement>("#picker-search")!
const system = document.querySelector<HTMLInputElement>("#picker-system")!
const list = document.querySelector<HTMLElement>("#picker-apps")!
const empty = document.querySelector<HTMLElement>("#picker-empty")!
const save = document.querySelector<HTMLButtonElement>("#picker-save")!
let rows: { app: InstalledPackage; row: HTMLLabelElement; radio: HTMLInputElement }[] = []
let onApply: (name: string) => void

function filterApps() {
  const query = search.value.trim().toLocaleLowerCase()
  let visible = 0
  save.disabled = true
  for (const { app, row, radio } of rows) {
    row.hidden = (!system.checked && app.is_system)
      || !`${app.label ?? ""} ${app.package_name}`.toLocaleLowerCase().includes(query)
    radio.disabled = row.hidden
    if (!row.hidden) {
      visible++
      if (radio.checked && row.dataset.current !== "true") save.disabled = false
    }
  }
  empty.hidden = visible > 0
}

export function openAppPicker(
  apps: InstalledPackage[],
  current: string | null,
  apply: (packageName: string) => void,
) {
  search.value = ""
  system.checked = apps.some((app) => app.package_name === current && app.is_system)
  onApply = apply
  rows = [...apps].sort((a, b) => (a.label ?? a.package_name).localeCompare(b.label ?? b.package_name))
    .map((app) => {
      const row = document.createElement("label")
      row.className = "picker-row"
      const radio = document.createElement("input")
      radio.type = "radio"
      radio.name = "app"
      radio.value = app.package_name
      radio.checked = app.package_name === current
      row.dataset.current = String(radio.checked)
      row.append(appIdentity(app.package_name, app.label), radio)
      return { app, row, radio }
    })
  list.replaceChildren(...rows.map(({ row }) => row))
  filterApps()
  dialog.showModal()
  list.scrollTop = 0
}

search.addEventListener("input", filterApps)
system.addEventListener("change", filterApps)
list.addEventListener("change", filterApps)
document.querySelector("#picker-cancel")!.addEventListener("click", () => dialog.close())
form.addEventListener("submit", (event) => {
  event.preventDefault()
  const selected = rows.find(({ radio, row }) => radio.checked && !row.hidden)
  if (save.disabled || !selected || !validPackageName(selected.app.package_name)) return
  dialog.close()
  onApply(selected.app.package_name)
})
