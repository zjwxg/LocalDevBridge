import { getVersion } from '@tauri-apps/api/app'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { open } from '@tauri-apps/plugin-dialog'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { relaunch } from '@tauri-apps/plugin-process'
import { applyProxySettings, showProxySettings, type PathMapping, type ProxyRule } from './proxy-settings'
import './style.css'

interface Settings {
  port: number
  lanEnabled: boolean
  history: boolean
  proxyBase?: string
  proxyRules: ProxyRule[]
  fallbackTarget: string | null
  snippet: string
}

interface Site {
  id: string
  name: string
  localHost: string
  enabled: boolean
  settings: Settings
}

interface Snapshot {
  running: boolean
  sites: Site[]
  missing: string[]
  accessible: string[]
  lanIp: string | null
}

interface Folder {
  directory: string
  port: number | null
  site?: Site
}

const app = document.querySelector<HTMLDivElement>('#app')!
app.innerHTML = `
  <header class="toolbar">
    <div class="identity">
      <span class="app-mark" aria-hidden="true"><i></i><i></i></span>
      <div><strong>LocalDevBridge</strong><span id="app-version">本地联调桥</span></div>
    </div>
    <div class="toolbar-actions">
      <button class="button secondary" id="update" hidden>更新</button>
      <button class="button secondary" id="about">关于</button>
      <button class="button primary" id="add"><span class="plus" aria-hidden="true">+</span> 导入 dist</button>
    </div>
  </header>
  <main>
    <section class="service" aria-label="Nginx 服务">
      <div class="service-info">
        <span class="signal" id="signal" aria-hidden="true"></span>
        <div><strong id="service-status">正在读取状态…</strong><span id="service-description"></span></div>
      </div>
      <button class="button secondary" id="service-action" disabled>启动 Nginx</button>
    </section>
    <section class="library" aria-labelledby="library-heading">
      <div class="section-header">
        <h1 id="library-heading">站点</h1><span id="site-count"></span>
      </div>
      <div id="sites" aria-busy="true"></div>
    </section>
  </main>
  <div class="drag-overlay" id="drag-overlay" hidden aria-hidden="true"><div><span class="drop-icon">↓</span><strong>松开以导入 dist</strong><span>请选择已打包的文件夹</span></div></div>
  <div class="notifications" id="notifications" aria-live="polite"></div>
  <dialog id="modal" aria-labelledby="modal-title"></dialog>
`

const list = document.querySelector<HTMLDivElement>('#sites')!
const add = document.querySelector<HTMLButtonElement>('#add')!
const updateButton = document.querySelector<HTMLButtonElement>('#update')!
const aboutButton = document.querySelector<HTMLButtonElement>('#about')!
const versionLabel = document.querySelector<HTMLElement>('#app-version')!
const serviceAction = document.querySelector<HTMLButtonElement>('#service-action')!
const serviceStatus = document.querySelector<HTMLElement>('#service-status')!
const serviceDescription = document.querySelector<HTMLElement>('#service-description')!
const signal = document.querySelector<HTMLElement>('#signal')!
const siteCount = document.querySelector<HTMLElement>('#site-count')!
const notifications = document.querySelector<HTMLDivElement>('#notifications')!
const dragOverlay = document.querySelector<HTMLDivElement>('#drag-overlay')!
const dialog = document.querySelector<HTMLDialogElement>('#modal')!

let data: Snapshot | undefined
let dataError = ''
let busy = ''
let trayBusy = false
let restoringFocus: HTMLElement | null = null
let requestClose = () => dialog.close()
let dropForDialog: ((directory: string) => void) | undefined
let appVersion = ''
let availableUpdate: Update | null = null
let checkingUpdate = false
let updateStatus = '尚未检查更新'

function escapeHtml(value: string) {
  return value.replace(/[&<>"']/g, char => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[char]!))
}

function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return '—'
  const units = ['B', 'KB', 'MB', 'GB']
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1)
  return `${(bytes / 1024 ** index).toFixed(index ? 1 : 0)} ${units[index]}`
}

function updateDialog(update: Update) {
  let total = 0
  let downloaded = 0
  let installing = false
  showDialog('compact', `${dialogHeader('发现新版本', `当前 ${update.currentVersion} → 新版本 ${update.version}`)}
    <div class="dialog-body form-stack">
      <div class="update-summary"><strong>LocalDevBridge v${escapeHtml(update.version)}</strong>${update.date ? `<span>${escapeHtml(update.date)}</span>` : ''}</div>
      ${update.body ? `<pre class="release-notes">${escapeHtml(update.body)}</pre>` : '<p class="hint">该版本没有提供更新说明。</p>'}
      <div class="update-progress" data-progress hidden><span><i data-bar></i></span><code data-progress-text>准备下载…</code></div>
      <p class="error" data-error role="alert" hidden></p>
      <p class="hint">安装前会停止 Nginx，并在更新后重启应用。</p>
    </div>
    <div class="dialog-footer"><button type="button" class="button secondary" data-later>稍后</button><button class="button primary" data-install data-auto-focus>下载并安装</button></div>`, () => { if (!installing) dialog.close() })
  const install = dialog.querySelector<HTMLButtonElement>('[data-install]')!
  const progress = dialog.querySelector<HTMLElement>('[data-progress]')!
  const bar = dialog.querySelector<HTMLElement>('[data-bar]')!
  const progressText = dialog.querySelector<HTMLElement>('[data-progress-text]')!
  dialog.querySelector('[data-later]')?.addEventListener('click', () => dialog.close())
  install.addEventListener('click', async () => {
    if (installing || busy || trayBusy) return
    installing = true
    busy = 'app-update'
    downloaded = 0
    total = 0
    bar.style.width = '0'
    render()
    dialogError('')
    progress.hidden = false
    dialogBusy(true)
    install.textContent = '正在下载…'
    try {
      await update.download(event => {
        if (event.event === 'Started') {
          total = event.data.contentLength ?? 0
          progressText.textContent = `已下载 0 / ${formatBytes(total)}`
        }
        if (event.event === 'Progress') {
          downloaded += event.data.chunkLength
          const percent = total ? Math.min(100, Math.round(downloaded / total * 100)) : 0
          bar.style.width = `${percent}%`
          progressText.textContent = total
            ? `${formatBytes(downloaded)} / ${formatBytes(total)} · ${percent}%`
            : `已下载 ${formatBytes(downloaded)}`
        }
        if (event.event === 'Finished') {
          bar.style.width = '100%'
          progressText.textContent = '下载完成，正在安装…'
        }
      })
      install.textContent = '正在安装…'
      await invoke('prepare_update')
      await update.install()
      dialog.close()
      notice('更新已安装，正在重启…')
      await relaunch()
    } catch (error) {
      installing = false
      dialogError(errorText(error))
      install.textContent = '重试安装'
      dialogBusy(false)
      busy = ''
      render()
      void refresh()
    }
  })
}

function renderUpdate() {
  updateButton.hidden = !availableUpdate
  updateButton.disabled = checkingUpdate || Boolean(busy) || trayBusy
  const status = dialog.querySelector<HTMLElement>('[data-version-status]')
  const checkButton = dialog.querySelector<HTMLButtonElement>('[data-check-version]')
  const installButton = dialog.querySelector<HTMLButtonElement>('[data-show-update]')
  if (status) status.textContent = checkingUpdate ? '正在检查更新…' : updateStatus
  if (checkButton) checkButton.disabled = updateButton.disabled
  if (installButton) {
    installButton.hidden = !availableUpdate
    installButton.disabled = updateButton.disabled
  }
}

async function checkUpdate() {
  if (checkingUpdate || busy || trayBusy) return
  checkingUpdate = true
  renderUpdate()
  try {
    const previouslyAvailable = availableUpdate
    availableUpdate = await check({ timeout: 15000 })
    updateStatus = availableUpdate ? `发现新版本 v${availableUpdate.version}` : '当前已是最新版本'
    if (previouslyAvailable) void previouslyAvailable.close().catch(() => {})
  } catch (error) {
    updateStatus = `检查更新失败，请重试。${errorText(error)}`
  } finally {
    checkingUpdate = false
    renderUpdate()
  }
}

function aboutDialog() {
  showDialog('compact', `${dialogHeader('关于 LocalDevBridge')}
    <div class="dialog-body form-stack">
      <div class="about-identity"><span class="app-mark" aria-hidden="true"><i></i><i></i></span>
        <div><strong>LocalDevBridge</strong><p class="hint">本地前后端联调工具 · <span data-app-version></span></p></div>
      </div>
      <div class="about-storage"><strong>数据目录</strong>
        <code class="address-preview" data-data-path>正在读取…</code>
        <button class="button secondary" data-pick-storage>更改数据目录</button>
      </div>
      <p class="hint" role="status" data-version-status></p>
      <p class="error" role="alert" data-error hidden></p>
    </div>
    <div class="dialog-footer"><button class="button secondary" data-check-version data-auto-focus>检查更新</button>
      <button class="button primary" data-show-update hidden>查看更新</button></div>`, () => { if (!busy) dialog.close() })
  dialog.querySelector<HTMLElement>('[data-app-version]')!.textContent = appVersion ? `v${appVersion}` : '版本未知'
  const dataPath = dialog.querySelector<HTMLElement>('[data-data-path]')!
  const storageButton = dialog.querySelector<HTMLButtonElement>('[data-pick-storage]')!
  const loadPath = async () => {
    storageButton.disabled = true
    try {
      dataPath.textContent = await invoke<string>('get_data_directory')
      storageButton.disabled = false
    } catch (error) {
      dataPath.textContent = errorText(error)
    }
  }
  void loadPath()
  storageButton.addEventListener('click', async () => {
    if (busy || trayBusy) return
    dialogError('')
    try {
      const parent = await open({ directory: true, title: '选择新数据目录的上级文件夹' })
      if (!parent || !dialog.contains(storageButton)) return
      storageDialog(parent)
    } catch (error) {
      dialogError(errorText(error))
    }
  })
  dialog.querySelector('[data-check-version]')?.addEventListener('click', () => void checkUpdate())
  dialog.querySelector('[data-show-update]')?.addEventListener('click', () => {
    if (availableUpdate && !checkingUpdate && !busy && !trayBusy) updateDialog(availableUpdate)
  })
  renderUpdate()
}

function storageDialog(parent: string) {
  showDialog('compact', `${dialogHeader('更改数据目录')}
    <div class="dialog-body form-stack">
      <p class="hint">将在所选位置下新建 LocalDevBridge-data 文件夹。现有站点、配置和日志会复制过去，原目录保留作为备份。请先停止 Nginx。</p>
      <code class="address-preview">${escapeHtml(parent)}</code>
      <p class="error" role="alert" data-error hidden></p>
    </div>
    <div class="dialog-footer"><button class="button secondary" data-back data-auto-focus>返回</button>
      <button class="button primary" data-confirm-storage>复制并切换</button></div>`, () => { if (!busy) aboutDialog() })
  dialog.querySelector('[data-back]')?.addEventListener('click', aboutDialog)
  dialog.querySelector<HTMLButtonElement>('[data-confirm-storage]')!.addEventListener('click', async () => {
    if (busy || trayBusy) return
    busy = 'change-storage'
    dialogError('')
    dialogBusy(true)
    render()
    try {
      data = await invoke<Snapshot>('change_data_directory', { parent })
      notice('已切换数据目录')
      busy = ''
      dialogBusy(false)
      aboutDialog()
    } catch (error) {
      dialogError(errorText(error))
      dialogBusy(false)
    } finally {
      busy = ''
      render()
    }
  })
}

function host(site: Site) {
  return `${site.localHost || `site-${site.id.replace(/-/g, '')}`}.localhost`
}

function address(site: Site, port = site.settings.port) {
  return `http://${host(site)}:${port}/`
}

function render() {
  aboutButton.disabled = Boolean(busy)
  renderUpdate()
  const running = data?.running ?? false
  const active = data?.sites.filter(site => site.enabled && !data?.missing.includes(site.id)).length ?? 0
  signal.dataset.state = busy.startsWith('service') || trayBusy ? 'busy' : running ? 'running' : 'stopped'
  serviceStatus.textContent = busy === 'service-start'
    ? '正在启动 Nginx…' : busy === 'service-stop'
      ? '正在停止 Nginx…' : trayBusy
        ? '正在切换 Nginx…' : data
          ? running ? 'Nginx 运行中' : 'Nginx 已停止'
          : dataError ? '读取状态失败' : '正在读取状态…'
  serviceDescription.textContent = data
    ? running ? `${data.accessible.length} 个站点可访问` : `${active} 个站点将在启动后恢复`
    : ''
  add.disabled = !data || Boolean(busy) || trayBusy
  serviceAction.disabled = !data || Boolean(busy) || trayBusy
  serviceAction.textContent = running ? '停止 Nginx' : '启动 Nginx'
  siteCount.textContent = data?.sites.length ? `${data.sites.length} 个` : ''
  list.setAttribute('aria-busy', String(!data && !dataError))
  const focused = document.activeElement instanceof HTMLElement ? document.activeElement.dataset.focus : undefined

  if (data?.sites.length) {
    const { lanIp } = data
    list.innerHTML = `<ul class="site-list">${data.sites.map(site => {
      const missing = data!.missing.includes(site.id)
      const accessible = data!.accessible.includes(site.id)
      const status = missing ? '产物缺失' : accessible ? '可访问' : site.enabled ? running ? '待应用' : '等待 Nginx 启动' : '已停用'
      const mode = accessible ? 'online' : missing || site.enabled ? 'waiting' : 'offline'
      const disabled = busy || trayBusy ? 'disabled' : ''
      const localUrl = escapeHtml(address(site))
      const lanUrl = accessible && site.settings.lanEnabled && lanIp
        ? escapeHtml(`http://${lanIp}:${site.settings.port}/`)
        : ''
      return `
        <li class="site" data-id="${site.id}">
          <div class="site-info">
            <div class="site-title"><strong>${escapeHtml(site.name)}</strong><span class="status ${mode}"><i></i>${status}</span></div>
            <div class="site-address"><code>${localUrl}</code><button class="copy" data-action="copy" data-focus="${site.id}-copy" value="${localUrl}" aria-label="复制本地访问地址">复制</button></div>
            ${lanUrl ? `<div class="site-address"><span class="site-address-label">局域网</span><code>${lanUrl}</code><button class="copy" data-action="copy" data-focus="${site.id}-copy-lan" value="${lanUrl}" aria-label="复制局域网访问地址">复制</button></div>` : ''}
            ${accessible && site.settings.lanEnabled && !lanIp ? '<div class="site-address-label">局域网入口暂不可用</div>' : ''}
          </div>
          <div class="site-actions">
            ${accessible ? `<button class="button open-site" data-action="open" data-focus="${site.id}-open" ${disabled}>打开 <span aria-hidden="true">↗</span></button>` : ''}
            <button class="button row-toggle" data-action="toggle" data-focus="${site.id}-toggle" ${disabled}>${site.enabled ? '停用' : '启用'}</button>
            <details class="more">
              <summary data-focus="${site.id}-more" aria-label="${escapeHtml(site.name)}的更多操作"><span aria-hidden="true">···</span></summary>
              <div class="menu">
                <button class="narrow-toggle" data-action="toggle" ${disabled}>${site.enabled ? '停用' : '启用'}</button>
                <button data-action="settings" ${disabled}>配置</button>
                <button data-action="host" ${disabled}>修改域名</button>
                <button data-action="update" ${disabled}>更新 dist</button>
                <button class="danger-text" data-action="delete" ${disabled}>删除站点</button>
              </div>
            </details>
          </div>
        </li>`
    }).join('')}</ul>`
  } else if (data) {
    list.innerHTML = `<div class="empty">
      <div class="empty-icon" aria-hidden="true"><span>↓</span></div>
      <h2>拖入 dist 文件夹</h2>
      <p>为打包好的前端项目分配一个固定本地地址。</p>
      <button class="button secondary" data-action="choose" data-focus="choose" ${busy || trayBusy ? 'disabled' : ''}>选择文件夹</button>
    </div>`
  } else if (dataError) {
    list.innerHTML = `<div class="empty"><h2>暂时无法打开站点列表</h2><p>${escapeHtml(dataError)}</p><button class="button secondary" data-action="refresh">重试</button></div>`
  }
  if (focused) {
    const control = list.querySelector<HTMLElement>(`[data-focus="${CSS.escape(focused)}"]`)
    if (control) control.focus()
    else if (focused.endsWith('-copy-lan')) {
      list.querySelector<HTMLElement>(`[data-focus="${CSS.escape(focused.replace(/-lan$/, ''))}"]`)?.focus()
    }
  }
}

function notice(message: string, failure = false) {
  const toast = document.createElement('div')
  toast.className = `toast${failure ? ' failure' : ''}`
  const text = document.createElement('span')
  text.textContent = message
  const close = document.createElement('button')
  close.textContent = '×'
  close.setAttribute('aria-label', '关闭提示')
  close.addEventListener('click', () => toast.remove())
  toast.append(text, close)
  notifications.append(toast)
  if (!failure) setTimeout(() => toast.remove(), 4300)
}

async function refresh() {
  try {
    const state = await invoke<Snapshot>('snapshot')
    if (!dataError && JSON.stringify(data) === JSON.stringify(state)) return
    data = state
    dataError = ''
  } catch (error) {
    dataError = errorText(error)
  }
  render()
}

function showDialog(variant: string, html: string, dismiss?: () => void) {
  if (!dialog.open) {
    restoringFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
  }
  dialog.className = variant
  dialog.innerHTML = html
  requestClose = dismiss ?? (() => dialog.close())
  dropForDialog = undefined
  if (!dialog.open) dialog.showModal()
  dialog.querySelector<HTMLButtonElement>('[data-close]')?.addEventListener('click', () => requestClose())
  dialog.querySelector<HTMLElement>('[data-auto-focus]')?.focus()
}

function dialogHeader(title: string, subheading = '') {
  return `<div class="dialog-header"><div><h2 id="modal-title">${escapeHtml(title)}</h2>
    ${subheading ? `<p>${escapeHtml(subheading)}</p>` : ''}</div><button class="icon-button" aria-label="关闭" type="button" data-close>×</button></div>`
}

function dialogError(message: string) {
  const element = dialog.querySelector<HTMLElement>('[data-error]')
  if (!element) return
  element.textContent = message
  element.hidden = !message
}

function dialogBusy(value: boolean) {
  dialog.setAttribute('aria-busy', String(value))
  dialog.querySelectorAll<HTMLButtonElement>('button').forEach(button => { button.disabled = value })
}

async function toggleService(next: boolean, inDialog = false) {
  if (busy || trayBusy) return false
  busy = next ? 'service-start' : 'service-stop'
  render()
  try {
    data = await invoke<Snapshot>('set_service', { running: next })
    return true
  } catch (error) {
    if (inDialog) dialogError(errorText(error))
    else notice(errorText(error), true)
    await refresh()
    return false
  } finally {
    busy = ''
    render()
  }
}

async function pickFolder(site?: Site) {
  try {
    const directory = await open({ directory: true, multiple: false, title: site ? `选择 ${site.name} 的新 dist` : '选择 dist 文件夹' })
    if (typeof directory === 'string') await confirmFolder(directory, site)
  } catch (error) {
    if (dialog.open) dialogError(errorText(error))
    else notice(errorText(error), true)
  }
}

async function confirmFolder(directory: string, site?: Site) {
  if (busy || trayBusy) return
  busy = 'inspect'
  render()
  try {
    const port = await invoke<number | null>('inspect_folder', { directory, updating: Boolean(site) })
    folderDialog({ directory, port, site })
  } catch (error) {
    if (dialog.open) {
      dialogError(errorText(error))
    } else {
      showDialog('compact', `${dialogHeader('重新选择 dist', '检查目录后可以重试。')}
        <div class="dialog-body"><p class="error" role="alert" data-error></p></div>
        <div class="dialog-footer"><button class="button secondary" data-cancel>取消</button><button class="button primary" data-pick data-auto-focus>选择文件夹</button></div>`)
      dialogError(errorText(error))
      dialog.querySelector('[data-cancel]')?.addEventListener('click', () => dialog.close())
      dialog.querySelector('[data-pick]')?.addEventListener('click', () => void pickFolder(site))
    }
  } finally {
    busy = ''
    render()
  }
}

function folderDialog(folder: Folder) {
  const { directory, site, port } = folder
  const defaultName = directory.split(/[\\/]/).filter(Boolean).at(-1) ?? ''
  showDialog('compact', `
    ${dialogHeader(site ? `更新 ${site.name}` : '导入站点', site ? '更新将沿用原来的访问地址和配置。' : '确认项目名称和本地地址。')}
    <form class="dialog-form">
      <div class="dialog-body form-stack">
        ${site ? '' : `<label>项目名称<input name="name" maxlength="80" value="${escapeHtml(defaultName === 'dist' ? '' : defaultName)}" placeholder="例如 商城前台" required data-auto-focus></label>`}
        <div class="field-label">dist 文件夹<div class="folder-path"><code title="${escapeHtml(directory)}">${escapeHtml(directory)}</code><button type="button" class="button secondary" data-pick>重选</button></div></div>
        <div class="field-label">${site ? '本地地址' : '本地端口'}<code class="address-preview">${site ? address(site) : port}</code></div>
        <p class="error" data-error role="alert" hidden></p>
        <p class="processing" role="status" hidden><span class="spinner"></span> 正在复制并应用 dist…</p>
      </div>
      <div class="dialog-footer"><button type="button" class="button secondary" data-cancel>取消</button><button class="button primary" ${site ? 'data-auto-focus' : ''}>${site ? '更新 dist' : '导入'}</button></div>
    </form>`, () => { if (!busy) dialog.close() })
  dropForDialog = next => void confirmFolder(next, site)
  dialog.querySelector('[data-pick]')?.addEventListener('click', () => void pickFolder(site))
  dialog.querySelector('[data-cancel]')?.addEventListener('click', () => requestClose())
  dialog.querySelector<HTMLFormElement>('form')!.addEventListener('submit', async event => {
    event.preventDefault()
    if (busy || trayBusy) return
    busy = 'import'
    const form = event.currentTarget as HTMLFormElement
    const name = String(new FormData(form).get('name') ?? '').trim()
    const processing = dialog.querySelector<HTMLElement>('.processing')!
    processing.hidden = false
    dialogError('')
    dialogBusy(true)
    render()
    try {
      if (site) {
        data = await invoke<Snapshot>('update_site', { id: site.id, directory })
        dialog.close()
        notice(`已更新 ${site.name}`)
      } else {
        const result = await invoke<{ snapshot: Snapshot; id: string }>('import_site', { directory, name, port })
        data = result.snapshot
        const created = data.sites.find(item => item.id === result.id)!
        importedDialog(created)
      }
    } catch (error) {
      await refresh()
      dialogError(errorText(error))
    } finally {
      busy = ''
      processing.hidden = true
      dialogBusy(false)
      render()
    }
  })
}

function importedDialog(site: Site) {
  const running = data?.running
  showDialog('compact', `${dialogHeader('站点已导入', site.name)}
    <div class="dialog-body form-stack"><code class="address-preview">${address(site)}</code>
    ${running ? '' : '<p class="hint">启动 Nginx 后，其他已启用的站点也会恢复。</p>'}
    <p class="error" data-error role="alert" hidden></p></div>
    <div class="dialog-footer"><button class="button secondary" data-cancel>稍后</button><button class="button primary" data-open data-auto-focus>${running ? '打开站点' : '启动 Nginx 并打开'}</button></div>`,
  () => { if (!busy) dialog.close() })
  dialog.querySelector('[data-cancel]')?.addEventListener('click', () => requestClose())
  dialog.querySelector<HTMLButtonElement>('[data-open]')!.addEventListener('click', async event => {
    const button = event.currentTarget as HTMLButtonElement
    dialogError('')
    dialogBusy(true)
    try {
      if (!data?.running) {
        button.textContent = '正在启动…'
        if (!await toggleService(true, true)) return
      }
      await invoke('open_site', { id: site.id })
      dialog.close()
    } catch (error) {
      dialogError(errorText(error))
    } finally {
      button.textContent = data?.running ? '打开站点' : '重试启动并打开'
      dialogBusy(false)
    }
  })
}

function deleteDialog(site: Site) {
  showDialog('compact', `${dialogHeader(`删除 ${site.name}？`)}
    <div class="dialog-body form-stack"><p class="hint">工具会移除站点配置和保存的 dist 副本。原始文件夹会保留。</p><p class="error" data-error role="alert" hidden></p></div>
    <div class="dialog-footer"><button class="button secondary" data-cancel data-auto-focus>取消</button><button class="button danger" data-delete>删除站点</button></div>`,
  () => { if (!busy) dialog.close() })
  dialog.querySelector('[data-cancel]')?.addEventListener('click', () => requestClose())
  dialog.querySelector('[data-delete]')?.addEventListener('click', async () => {
    if (busy || trayBusy) return
    busy = 'delete'
    const next = data?.sites.findIndex(candidate => candidate.id === site.id) ?? 0
    dialogBusy(true)
    try {
      data = await invoke<Snapshot>('delete_site', { id: site.id })
      restoringFocus = null
      dialog.close()
      notice(`已删除 ${site.name}`)
      const adjacent = data.sites[Math.min(next, data.sites.length - 1)]
      setTimeout(() => (adjacent ? list.querySelector<HTMLElement>(`[data-focus="${adjacent.id}-more"]`) : add)?.focus(), 0)
    } catch (error) {
      await refresh()
      dialogError(errorText(error))
    } finally {
      busy = ''
      dialogBusy(false)
      render()
    }
  })
}

function hostDialog(site: Site) {
  const current = site.localHost || `site-${site.id.replace(/-/g, '')}`
  showDialog('compact', `${dialogHeader('修改本地域名', '只修改 .localhost 前面的部分；端口和其他配置保持不变。')}
    <form class="dialog-form">
      <div class="dialog-body form-stack">
        <label>本地域名前缀<div class="host-field"><input name="localHost" maxlength="63" value="${escapeHtml(current)}" placeholder="${escapeHtml(current)}" pattern="[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?" required data-auto-focus><span>.localhost</span></div></label>
        <div class="field-label">当前地址<code class="address-preview" data-address>${address(site)}</code></div>
        <p class="hint">可使用字母、数字和连字符，不能以连字符开头或结尾。修改后旧地址会立即失效。</p>
        <p class="error" data-error role="alert" hidden></p>
        <p class="processing" role="status" hidden><span class="spinner"></span> 正在校验并应用新域名…</p>
      </div>
      <div class="dialog-footer"><button type="button" class="button secondary" data-cancel>取消</button><button class="button primary">保存并应用</button></div>
    </form>`, () => { if (!busy) dialog.close() })
  const form = dialog.querySelector<HTMLFormElement>('form')!
  const input = form.elements.namedItem('localHost') as HTMLInputElement
  const preview = dialog.querySelector<HTMLElement>('[data-address]')!
  dialog.querySelector('[data-cancel]')?.addEventListener('click', () => requestClose())
  form.addEventListener('input', () => {
    const value = input.value.trim().toLowerCase().replace(/\.localhost$/i, '')
    preview.textContent = `http://${value || current}.localhost:${site.settings.port}/`
    dialogError('')
  })
  form.addEventListener('submit', async event => {
    event.preventDefault()
    if (busy || trayBusy || !form.checkValidity()) {
      form.reportValidity()
      return
    }
    const nextHost = input.value.trim().toLowerCase().replace(/\.localhost$/i, '')
    if (nextHost === current) {
      dialog.close()
      return
    }
    busy = 'host'
    dialogError('')
    dialogBusy(true)
    dialog.querySelector<HTMLElement>('.processing')!.hidden = false
    try {
      data = await invoke<Snapshot>('rename_site_host', { id: site.id, localHost: input.value })
      const renamed = data.sites.find(candidate => candidate.id === site.id)
      dialog.close()
      notice(data.running && site.enabled ? `域名已改为 ${renamed ? host(renamed) : nextHost + '.localhost'}` : `域名已保存，站点启用后生效`)
    } catch (error) {
      const message = errorText(error)
      await refresh()
      dialogError(message)
      dialogBusy(false)
      dialog.querySelector<HTMLElement>('.processing')!.hidden = true
    } finally {
      busy = ''
      render()
    }
  })
  input.select()
}

function proxyRuleFields(rule: PathMapping) {
  return `<div class="proxy-rule form-stack" data-proxy-rule>
    <div class="proxy-rule-path">
      <label>前端路径<input name="proxySource" value="${escapeHtml(rule.source)}" placeholder="/api/" spellcheck="false" required></label>
      <span class="proxy-arrow" aria-hidden="true">→</span>
      <label>后端路径<input name="proxyDestination" value="${escapeHtml(rule.destination)}" placeholder="留空保留原路径" spellcheck="false"></label>
    </div>
    <div class="proxy-rule-actions">
      <button type="button" class="proxy-link" data-toggle-upstream aria-expanded="${Boolean(rule.override)}">单独指定后端</button>
      <button type="button" class="proxy-link" data-remove-rule aria-label="移除此代理规则">移除</button>
    </div>
    <label ${rule.override ? '' : 'hidden'}>此规则的后端地址<input name="proxyOverride" value="${escapeHtml(rule.override)}" placeholder="留空使用上方的后端地址" spellcheck="false"></label>
  </div>`
}

function settingsDialog(site: Site) {
  const original = site.settings
  const proxy = showProxySettings(original)
  showDialog('drawer', `${dialogHeader(`${site.name} · 配置`)}
    <div class="tabs" role="tablist" aria-label="配置视图">
      <button type="button" role="tab" id="common-tab" aria-selected="true" aria-controls="common-panel" data-tab data-auto-focus>常用设置</button>
      <button type="button" role="tab" id="raw-tab" aria-selected="false" aria-controls="raw-panel" data-tab tabindex="-1">Nginx 配置</button>
    </div>
    <form class="dialog-form">
      <div class="dialog-body">
        <div class="form-stack" role="tabpanel" id="common-panel" aria-labelledby="common-tab">
          <label class="field-label">本地端口<input type="number" name="port" min="1024" max="65535" required value="${original.port}"><code class="address-preview" data-address>${address(site, original.port)}</code></label>
          <label class="check-field">
            <span><strong id="lan-label">允许局域网访问</strong><small id="lan-hint">设备需连接同一局域网，本机防火墙需放行站点端口。</small></span>
            <input name="lanEnabled" type="checkbox" aria-labelledby="lan-label" aria-describedby="lan-hint" ${original.lanEnabled ? 'checked' : ''}>
          </label>
          <label class="check-field"><span><strong>History 路由回退</strong><small>直接访问或刷新前端子页面时回退到 index.html。</small></span><input name="history" type="checkbox" ${original.history ? 'checked' : ''}></label>
          <section class="form-stack proxy-fields" aria-label="代理配置">
            <label>后端地址<input name="proxyBase" value="${escapeHtml(proxy.primary)}" aria-describedby="proxy-hint" placeholder="http://127.0.0.1:3000" spellcheck="false"></label>
            <p class="hint" id="proxy-hint"></p>
            <details class="proxy-details" data-rule-section ${proxy.mappings.length ? 'open' : ''}>
              <summary>路径规则<span data-rule-count></span></summary>
              <div class="form-stack proxy-details-body">
                <p class="hint">例如前端路径填 /api/，后端路径填 /，请求 /api/users 就会转发到 /users。</p>
                <div class="form-stack" data-proxy-rules>${proxy.mappings.map(proxyRuleFields).join('')}</div>
                <button type="button" class="button secondary" data-add-rule><span aria-hidden="true">+</span> 添加规则</button>
                <div class="form-stack proxy-fallback" data-fallback-controls>
                  <label class="check-field"><span><strong>未匹配的请求也转发</strong><small>静态文件和 History 页面优先，其余请求按原路径转发。</small></span><input name="fallbackEnabled" type="checkbox" ${proxy.fallback ? 'checked' : ''}></label>
                  <details class="proxy-address-override" data-fallback-address ${proxy.fallbackOverride ? 'open' : ''}>
                    <summary>为未匹配请求单独指定后端</summary>
                    <label>后端地址<input name="fallbackOverride" value="${escapeHtml(proxy.fallbackOverride)}" placeholder="留空使用上方的后端地址" spellcheck="false"></label>
                  </details>
                </div>
              </div>
            </details>
          </section>
        </div>
        <div class="form-stack" role="tabpanel" id="raw-panel" aria-labelledby="raw-tab" hidden>
          <label>自定义片段<textarea name="snippet" rows="6" maxlength="8192" spellcheck="false" placeholder='add_header X-Preview "local";'>${escapeHtml(original.snippet)}</textarea></label>
          <p class="hint">每行一条指令。支持 add_header、expires、gzip 和 client_max_body_size。</p>
          <div class="field-label">完整配置预览<pre class="code-preview" data-preview tabindex="0"></pre></div>
        </div>
        <p class="error" data-error role="alert" hidden></p>
        <p class="processing" role="status" hidden><span class="spinner"></span> 正在校验并保存配置…</p>
      </div>
      <div class="dialog-footer"><button type="button" class="button secondary" data-cancel>取消</button><button class="button primary" data-save>保存并应用</button></div>
    </form>
    <div class="discard" hidden><div><h3>放弃未保存的配置？</h3><p>当前修改尚未应用。</p><div class="discard-actions"><button class="button secondary" data-keep>继续编辑</button><button class="button danger" data-discard>放弃修改</button></div></div></div>`)

  const form = dialog.querySelector<HTMLFormElement>('form')!
  const tabs = Array.from(dialog.querySelectorAll<HTMLButtonElement>('[data-tab]'))
  const preview = dialog.querySelector<HTMLPreElement>('[data-preview]')!
  const snippet = form.elements.namedItem('snippet') as HTMLTextAreaElement
  const rules = form.querySelector<HTMLElement>('[data-proxy-rules]')!
  const addRule = form.querySelector<HTMLButtonElement>('[data-add-rule]')!
  const rulesSection = form.querySelector<HTMLDetailsElement>('[data-rule-section]')!
  const ruleCount = form.querySelector<HTMLElement>('[data-rule-count]')!
  const proxyHint = form.querySelector<HTMLElement>('#proxy-hint')!
  const fallbackControls = form.querySelector<HTMLElement>('[data-fallback-controls]')!
  const fallbackAddress = form.querySelector<HTMLDetailsElement>('[data-fallback-address]')!
  const primary = form.elements.namedItem('proxyBase') as HTMLInputElement
  const fallbackEnabled = form.elements.namedItem('fallbackEnabled') as HTMLInputElement
  const fallbackOverride = form.elements.namedItem('fallbackOverride') as HTMLInputElement
  let timer: ReturnType<typeof setTimeout> | undefined
  let revision = 0
  const settings = (): Settings => {
    const fields = new FormData(form)
    const destinations = fields.getAll('proxyDestination')
    const overrides = fields.getAll('proxyOverride')
    return {
      port: Number(fields.get('port')),
      lanEnabled: fields.has('lanEnabled'),
      history: fields.has('history'),
      ...applyProxySettings(original, {
        primary: primary.value,
        mappings: fields.getAll('proxySource').map((source, index) => ({
          source: String(source),
          destination: String(destinations[index]),
          override: String(overrides[index]),
        })),
        fallback: fallbackEnabled.checked,
        fallbackOverride: fallbackOverride.value,
      }),
      snippet: String(fields.get('snippet')),
    }
  }
  const draftText = () => JSON.stringify(Array.from(new FormData(form)))
  const originalText = draftText()

  const refreshPreview = () => {
    clearTimeout(timer)
    const token = ++revision
    timer = setTimeout(async () => {
      try {
        const text = await invoke<string>('preview_site', { id: site.id, settings: settings() })
        if (token !== revision || !dialog.contains(preview)) return
        preview.replaceChildren(...text.trimEnd().split('\n').map(line => {
          const span = document.createElement('span')
          span.textContent = line || ' '
          return span
        }))
      } catch (error) {
        if (token === revision && dialog.contains(preview)) preview.textContent = errorText(error)
      }
    }, 160)
  }

  const selectTab = (selected: HTMLButtonElement) => {
    tabs.forEach(tab => {
      const active = tab === selected
      tab.setAttribute('aria-selected', String(active))
      tab.tabIndex = active ? 0 : -1
      document.getElementById(tab.getAttribute('aria-controls')!)!.hidden = !active
    })
    selected.focus()
    if (selected.id === 'raw-tab') refreshPreview()
  }

  for (const tab of tabs) {
    tab.addEventListener('click', () => selectTab(tab))
    tab.addEventListener('keydown', event => {
      const next = event.key === 'Home' ? tabs[0] : event.key === 'End' ? tabs[1]
        : ['ArrowLeft', 'ArrowRight'].includes(event.key) ? tabs.find(item => item !== tab) : undefined
      if (next) {
        event.preventDefault()
        selectTab(next)
      }
    })
  }

  const discard = dialog.querySelector<HTMLDivElement>('.discard')!
  const continueEditing = () => {
    discard.hidden = true
    form.inert = false
    tabs.forEach(tab => { tab.inert = false })
    dialog.querySelector<HTMLButtonElement>('[data-cancel]')?.focus()
  }
  requestClose = () => {
    if (busy) return
    if (!discard.hidden) return continueEditing()
    if (draftText() === originalText) return dialog.close()
    discard.hidden = false
    form.inert = true
    tabs.forEach(tab => { tab.inert = true })
    dialog.querySelector<HTMLButtonElement>('[data-keep]')?.focus()
  }
  dialog.querySelector('[data-keep]')?.addEventListener('click', continueEditing)
  dialog.querySelector('[data-discard]')?.addEventListener('click', () => dialog.close())
  dialog.querySelector('[data-cancel]')?.addEventListener('click', () => requestClose())

  const updateProxyFields = () => {
    const count = rules.childElementCount
    ruleCount.textContent = count ? `${count} 条` : '选填'
    primary.required = count > 0
    fallbackControls.hidden = count === 0
    fallbackAddress.hidden = !fallbackEnabled.checked
    proxyHint.textContent = count
      ? '规则默认共用这个后端地址。'
      : '只填地址时，静态文件未命中的请求按原路径转发。留空可预览静态页面。'
  }
  updateProxyFields()
  const draftChanged = () => {
    const port = Number((form.elements.namedItem('port') as HTMLInputElement).value)
    form.querySelector('[data-address]')!.textContent = port >= 1024 && port <= 65535 ? address(site, port) : '—'
    updateProxyFields()
    dialogError('')
    if (tabs[1].getAttribute('aria-selected') === 'true') refreshPreview()
  }
  form.addEventListener('input', draftChanged)
  addRule.addEventListener('click', () => {
    rules.insertAdjacentHTML('beforeend', proxyRuleFields({ source: '', destination: '', override: '' }))
    rules.lastElementChild?.querySelector('input')?.focus()
    draftChanged()
  })
  rules.addEventListener('click', event => {
    if (!(event.target instanceof Element)) return
    const button = event.target.closest<HTMLButtonElement>('button')
    const rule = button?.closest('[data-proxy-rule]')
    if (!rule) return
    if (button?.hasAttribute('data-toggle-upstream')) {
      const field = rule.querySelector<HTMLInputElement>('input[name="proxyOverride"]')!
      const label = field.closest('label')!
      label.hidden = !label.hidden
      button.setAttribute('aria-expanded', String(!label.hidden))
      if (!label.hidden) field.focus()
      return
    }
    const adjacent = rule.nextElementSibling ?? rule.previousElementSibling
    rule.remove()
    const focusTarget = adjacent?.querySelector('input') ?? addRule
    focusTarget.focus()
    draftChanged()
  })
  form.addEventListener('submit', async event => {
    event.preventDefault()
    if (busy || trayBusy) return
    if (!form.checkValidity()) {
      selectTab(tabs[0])
      if (rules.querySelector(':invalid')) rulesSection.open = true
      form.reportValidity()
      return
    }
    let draft: Settings
    try {
      draft = settings()
    } catch (error) {
      selectTab(tabs[0])
      dialogError(errorText(error))
      form.querySelector('[data-error]')?.scrollIntoView({ block: 'nearest' })
      return
    }
    busy = 'settings'
    dialogError('')
    dialogBusy(true)
    const processing = dialog.querySelector<HTMLElement>('.processing')!
    processing.hidden = false
    try {
      data = await invoke<Snapshot>('save_site', { id: site.id, settings: draft })
      dialog.close()
      notice(data.running && site.enabled ? '配置已应用' : '配置已保存，站点启用后生效')
    } catch (error) {
      const message = errorText(error)
      await refresh()
      dialogError(message)
      const line = /自定义片段第 (\d+) 行/.exec(message)
      if (line) {
        dialogBusy(false)
        selectTab(tabs[1])
        const lines = snippet.value.split('\n')
        const index = Number(line[1]) - 1
        const start = lines.slice(0, index).reduce((sum, text) => sum + text.length + 1, 0)
        snippet.focus()
        snippet.setSelectionRange(start, start + (lines[index]?.length ?? 0))
      }
    } finally {
      busy = ''
      processing.hidden = true
      dialogBusy(false)
      render()
    }
  })
  form.noValidate = true
}

async function copyAddress(value: string) {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(value)
      notice('已复制访问地址')
      return
    } catch {}
  }
  const text = document.createElement('textarea')
  text.className = 'clipboard-fallback'
  text.value = value
  const active = document.activeElement
  document.body.append(text)
  text.select()
  const copied = document.execCommand('copy')
  text.remove()
  if (active instanceof HTMLElement) active.focus()
  if (copied) notice('已复制访问地址')
  else notice(`复制失败。地址为 ${value}`, true)
}

list.addEventListener('click', async event => {
  const target = (event.target as HTMLElement).closest<HTMLButtonElement>('button[data-action]')
  if (!target || target.disabled) return
  const { action } = target.dataset
  const site = data?.sites.find(candidate => candidate.id === target.closest<HTMLElement>('.site')?.dataset.id)
  const more = target.closest<HTMLDetailsElement>('details')
  if (more) {
    more.open = false
    more.querySelector<HTMLElement>('summary')?.focus()
  }
  if (action === 'choose') return void pickFolder()
  if (action === 'refresh') return void refresh()
  if (!site) return
  if (action === 'copy') return void copyAddress(target.value)
  if (busy || trayBusy) return
  if (action === 'settings') return settingsDialog(site)
  if (action === 'host') return hostDialog(site)
  if (action === 'delete') return deleteDialog(site)
  if (action === 'update') {
    showDialog('compact', `${dialogHeader(`更新 ${site.name}`, '拖入新的 dist 或从磁盘选择。')}
      <div class="dialog-body form-stack"><code class="address-preview">${address(site)}</code><p class="error" role="alert" data-error hidden></p></div>
      <div class="dialog-footer"><button class="button secondary" data-cancel>取消</button><button class="button primary" data-pick data-auto-focus>选择文件夹</button></div>`)
    dropForDialog = directory => void confirmFolder(directory, site)
    dialog.querySelector('[data-cancel]')?.addEventListener('click', () => dialog.close())
    dialog.querySelector('[data-pick]')?.addEventListener('click', () => void pickFolder(site))
    return
  }
  try {
    if (action === 'open') await invoke('open_site', { id: site.id })
    if (action === 'toggle') {
      target.disabled = true
      busy = 'site-toggle'
      target.textContent = site.enabled ? '正在停用…' : '正在启用…'
      data = await invoke<Snapshot>('set_site_enabled', { id: site.id, enabled: !site.enabled })
    }
  } catch (error) {
    notice(errorText(error), true)
    await refresh()
  } finally {
    if (action === 'toggle') {
      busy = ''
      render()
    }
  }
})

document.addEventListener('click', event => {
  list.querySelectorAll<HTMLDetailsElement>('details[open]').forEach(menu => {
    if (!menu.contains(event.target as Node)) menu.open = false
  })
})

list.addEventListener('keydown', event => {
  const target = event.target as HTMLElement
  const menu = target.closest<HTMLDetailsElement>('details')
  if (!menu) return
  const summary = menu.querySelector<HTMLElement>('summary')!
  if (event.key === 'Escape') {
    menu.open = false
    summary.focus()
  }
  if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
    event.preventDefault()
    menu.open = true
    const options = [...menu.querySelectorAll('button:not(:disabled)')].filter(button => (button as HTMLElement).offsetWidth) as HTMLButtonElement[]
    const index = options.indexOf(target as HTMLButtonElement)
    const next = event.key === 'Home' ? 0
      : event.key === 'End' || (index < 0 && event.key === 'ArrowUp') ? options.length - 1
        : (index + (event.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length
    options[next]?.focus()
  }
})

dialog.addEventListener('cancel', event => {
  event.preventDefault()
  requestClose()
})

dialog.addEventListener('close', () => {
  dialog.setAttribute('aria-busy', 'false')
  dropForDialog = undefined
  const previous = restoringFocus
  restoringFocus = null
  if (!previous) return
  if (previous.isConnected) previous.focus()
  else if (previous.dataset.focus) {
    (list.querySelector<HTMLElement>(`[data-focus="${CSS.escape(previous.dataset.focus)}"]`) ?? add).focus()
  }
})

add.addEventListener('click', () => void pickFolder())
aboutButton.addEventListener('click', aboutDialog)
updateButton.addEventListener('click', () => {
  if (availableUpdate && !dialog.open && !busy && !trayBusy) updateDialog(availableUpdate)
})
serviceAction.addEventListener('click', () => void toggleService(!data?.running))
render()
void refresh()
void getVersion().then(version => {
  appVersion = version
  versionLabel.textContent = `v${version}`
  const versionText = dialog.querySelector<HTMLElement>('[data-app-version]')
  if (versionText) versionText.textContent = `v${version}`
}).catch(error => notice(errorText(error), true))
void checkUpdate()

Promise.all([
  getCurrentWebview().onDragDropEvent(event => {
    const { payload } = event
    if (payload.type === 'leave') dragOverlay.hidden = true
    if (payload.type === 'enter' || payload.type === 'over') {
      dragOverlay.hidden = Boolean(busy || trayBusy || (dialog.open && !dropForDialog))
    }
    if (payload.type === 'drop') {
      dragOverlay.hidden = true
      if (busy || trayBusy || (dialog.open && !dropForDialog)) return
      if (payload.paths.length !== 1) return notice('一次请选择一个 dist 文件夹。', true)
      if (dropForDialog) dropForDialog(payload.paths[0])
      else void confirmFolder(payload.paths[0])
    }
  }),
  listen('localwebserver-refresh', () => void refresh()),
  listen<string>('localwebserver-error', event => notice(event.payload, true)),
  listen<boolean>('localwebserver-busy', event => { trayBusy = event.payload; render() }),
]).catch(error => notice(errorText(error), true))

setInterval(() => {
  if (!busy && !trayBusy && data?.running) void refresh()
}, 4000)
