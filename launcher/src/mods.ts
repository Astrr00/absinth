import { icons } from './controls'
import { t } from './i18n'
import { esc, renderSwitch } from './ui'

type ModFile = { name: string; enabled: boolean; conflict: boolean }
type NativeMod = ModFile & { path: string; folder: string; shadowed: boolean; viaViceHook: boolean }
type Vise = {
  enabled: boolean; canToggle: boolean; pluginsDir: string; scriptsDir: string
  watch: boolean; plugins: ModFile[]; scripts: ModFile[]
}

export interface ModConflict {
  fileName: string
  kind: string
  locations: string[]
}

export interface ModInstallReport {
  installed: string[]
  overwritten: string[]
  skipped: string[]
  targetDir: string
}

export interface ModProfile {
  id: string
  name: string
  builtin: boolean
  disableNativeMods: boolean
  viseEnabled: boolean
  disabledMods: string[]
  disabledVisePlugins: string[]
  disabledViseScripts: string[]
}

export interface ModProfileApplyResult {
  profileName: string
  disableNativeMods: boolean
  changedCount: number
}

export interface ModsViewOptions {
  profiles?: ModProfile[]
  activeProfileId?: string | null
  dragOver?: boolean
  installing?: boolean
}

export interface ModList {
  folders: { path: string; exists: boolean; default: boolean; fromEnv: boolean }[]
  mods: NativeMod[]
  noMods: boolean
  warnings: string[]
  conflicts?: ModConflict[]
  vise: Vise | null
}

// Each row is bound to the exact file shown. A rescan or reordering never
// retargets a click to another file at the same position.
export type ModChange =
  | { kind: 'native' | 'vise' }
  | { kind: 'file'; path: string }
  | { kind: 'plugin' | 'script'; name: string }

const DEFAULT_MOD_PROFILES: readonly ModProfile[] = [
  {
    id: 'vanilla',
    name: 'Vanilla — All Mods Off',
    builtin: true,
    disableNativeMods: true,
    viseEnabled: false,
    disabledMods: [],
    disabledVisePlugins: [],
    disabledViseScripts: [],
  },
  {
    id: 'coop-safe',
    name: 'Co-op Safe',
    builtin: true,
    disableNativeMods: true,
    viseEnabled: false,
    disabledMods: [],
    disabledVisePlugins: [],
    disabledViseScripts: [],
  },
]

function tx(source: string, ...args: (string | number)[]): string {
  return esc(t(source, ...args))
}

export function modProfileDisplayName(profile: Pick<ModProfile, 'id' | 'name' | 'builtin'>): string {
  if (!profile.builtin) return profile.name
  if (profile.id === 'vanilla') return t('Vanilla')
  if (profile.id === 'coop-safe') return t('Co-op Safe')
  return t(profile.name)
}

function modProfileTooltip(profile: Pick<ModProfile, 'id' | 'name' | 'builtin'>): string {
  if (!profile.builtin) return profile.name
  if (profile.id === 'vanilla') return t('Vanilla — All Mods Off')
  if (profile.id === 'coop-safe') return t('Disables native mods and VISE for clean Co-op sessions.')
  return t(profile.name)
}

function conflictKindLabel(kind: string): string {
  switch (kind) {
    case 'native':
      return t('Native mods')
    case 'vise-plugin':
      return t('VISE plugins')
    case 'vise-script':
      return t('VISE scripts')
    case 'native+vise':
      return t('Native + VISE')
    default:
      return kind
  }
}

function renderDropzone(busy: boolean, dragOver: boolean, installing: boolean): string {
  const locked = busy || installing
  return `<section class="card mod-dropzone${dragOver ? ' is-drag-over' : ''}" id="mods-dropzone" aria-label="${tx('Install mods')}">
    <div class="mod-dropzone-main">
      <span class="mod-dropzone-icon" aria-hidden="true">${icons.upload}</span>
      <div class="mod-dropzone-copy">
        <h3 class="mod-section-title">${tx('Install mods')}</h3>
        <p class="setting-desc">${tx('Drop .zip, .asi or .dll files here to install')}</p>
      </div>
    </div>
    <button type="button" class="btn sm primary" id="mods-install" data-action="mods-install"${locked ? ' disabled' : ''}>
      ${icons.upload}<span>${installing ? tx('Installing…') : tx('Install mod…')}</span>
    </button>
  </section>`
}

function renderProfilesBar(
  profiles: readonly ModProfile[],
  activeProfileId: string | null | undefined,
  busy: boolean,
): string {
  const pills = profiles.map(profile => {
    const active = Boolean(activeProfileId) && profile.id === activeProfileId
    const label = modProfileDisplayName(profile)
    const tip = modProfileTooltip(profile)
    if (profile.builtin) {
      return `<button type="button" class="mod-profile-pill${active ? ' is-active' : ''}" data-mod-profile-apply="${esc(profile.id)}"
        title="${esc(tip)}" aria-pressed="${active}"${busy ? ' disabled' : ''}>
        ${active ? icons.check : ''}<span>${esc(label)}</span>
      </button>`
    }
    return `<span class="mod-profile-custom${active ? ' is-active' : ''}">
      <button type="button" class="mod-profile-apply" data-mod-profile-apply="${esc(profile.id)}"
        title="${esc(tip)}" aria-pressed="${active}"${busy ? ' disabled' : ''}>
        ${active ? icons.check : ''}<span>${esc(label)}</span>
      </button>
      <button type="button" class="mod-profile-del" data-mod-profile-delete="${esc(profile.id)}"
        title="${tx('Delete {0}', label)}" aria-label="${tx('Delete {0}', label)}"${busy ? ' disabled' : ''}>
        ${icons.trash}
      </button>
    </span>`
  }).join('')

  return `<section class="card mod-profiles-card" id="mod-profiles-bar" aria-label="${tx('Mod Profiles')}">
    <div class="mod-profiles-head">
      <div class="mod-profiles-copy">
        <h3 class="mod-section-title">${tx('Mod Profiles')}</h3>
        <p class="setting-desc">${tx('Switch between clean presets or save your current mod loadout.')}</p>
      </div>
      <button type="button" class="btn sm" id="mods-profile-save" data-action="mods-profile-save"${busy ? ' disabled' : ''}>
        ${icons.plus}<span>${tx('Save Profile')}</span>
      </button>
    </div>
    <div class="mod-profile-list" role="group" aria-label="${tx('Mod Profiles')}">
      ${pills}
    </div>
  </section>`
}

function renderConflictsCard(conflicts: readonly ModConflict[]): string {
  if (!conflicts.length) return ''
  const items = conflicts.map(item => `<li class="mod-conflict-item">
    <div class="mod-conflict-head">
      <strong class="mod-conflict-name"><bdi dir="ltr">${esc(item.fileName)}</bdi></strong>
      <span class="mod-conflict-kind">${esc(conflictKindLabel(item.kind))}</span>
    </div>
    <div class="mod-conflict-locs">
      ${item.locations.map(loc => `<bdi class="mod-path" dir="ltr">${esc(loc)}</bdi>`).join('')}
    </div>
  </li>`).join('')

  return `<section class="card mod-conflicts-card" id="mods-conflicts" role="alert">
    <div class="mod-conflicts-head">
      <span class="mod-conflicts-icon" aria-hidden="true">${icons.info}</span>
      <div>
        <h3 class="mod-section-title">${tx('Mod conflicts detected ({0})', conflicts.length)}</h3>
        <p class="setting-desc">${tx('Multiple copies of the same file were found. Remove or rename duplicates so only one copy loads.')}</p>
      </div>
    </div>
    <ul class="mod-conflicts-list">${items}</ul>
  </section>`
}

export function renderMods(
  list: ModList | undefined,
  extra: string,
  nativeOff: boolean,
  busy: boolean,
  options: ModsViewOptions = {},
): string {
  const refresh = `<button class="btn sm" id="mods-refresh" data-action="mods-refresh">${icons.refresh}${esc(t('Refresh'))}</button>`
  if (!list) return `<div class="mod-head">${refresh}</div>`
  function folder(kind: string, path: string, title: string) {
    return `<div class="mod-folder">
      <div><strong>${esc(title)}</strong><bdi class="mod-path" dir="ltr">${esc(path)}</bdi></div>
      <button class="btn sm" data-action="mods-open" data-folder="${kind}" id="mods-open-${kind}">${icons.folder}${esc(t('Open folder'))}</button>
    </div>`
  }
  function row(label: string, change: ModChange, checked: boolean, note = '', locked = false) {
    const key = encodeURIComponent(JSON.stringify(change))
    return `<label class="mod-row"><span><bdi>${esc(label)}</bdi>${note ? `<small>${esc(note)}</small>` : ''}</span>
      ${renderSwitch('mod', key, label, checked, busy || locked)}</label>`
  }
  const disabled = nativeOff || list.noMods
  const paused = t('Inactive')
  const conflict = t('File conflict')
  const conflicts = list.conflicts ?? []
  const profiles = options.profiles?.length ? options.profiles : DEFAULT_MOD_PROFILES
  const dragOver = Boolean(options.dragOver)
  const installing = Boolean(options.installing)

  const native = list.folders.map(dir => {
    const kind = dir.default ? 'default' : 'extra'
    const title = dir.fromEnv ? 'LARP_MODS_DIR' : dir.default ? t('Mods folder') : t('Extra mods folder')
    const files = list.mods.filter(file => file.folder === dir.path)
    return folder(kind, dir.path, title) + files.map(file => {
      const note = file.conflict ? conflict : file.shadowed ? t('Duplicate name') : disabled ? paused : file.viaViceHook ? 'ViceHook' : ''
      return row(file.name, { kind: 'file', path: file.path }, file.enabled, note, file.conflict)
    }).join('')
  }).join('')
  const vise = list.vise
  function group(kind: 'plugin' | 'script', path: string, files: ModFile[]) {
    const title = kind === 'plugin' ? t('Plugins') : t('Scripts')
    const inactive = !vise?.enabled || (kind === 'script' &&
      !vise.plugins.some(file => file.enabled && file.name.toLowerCase() === 'vise-luau.asi'))
    return folder(kind + 's', path, title) + files.map(file =>
      row(file.name, { kind, name: file.name }, file.enabled, file.conflict ? conflict : inactive ? paused : '', file.conflict),
    ).join('')
  }
  const visePanel = vise ? `
    <section class="card">
      ${row('VISE', { kind: 'vise' }, vise.enabled, vise.canToggle ? '' : t('Check the VISE installation.'), !vise.canToggle)}
      ${group('plugin', vise.pluginsDir, vise.plugins)}
      ${group('script', vise.scriptsDir, vise.scripts)}
      ${vise.scripts.length ? `<p class="setting-desc">${esc(t('Scripts require vise-luau.asi.'))} ${vise.watch ? '' : esc(t('Live reload is off.'))}</p>` : ''}
    </section>` : ''
  return `<div class="mods-page">
    <div class="mod-head"><p class="setting-desc">${esc(t('Only add mods you trust. Copy .dll or .asi files directly into the mods folder.'))}</p>${refresh}</div>
    ${busy ? `<p class="callout" role="status">${esc(t('Stop the current operation before changing mods.'))}</p>` : ''}
    ${renderDropzone(busy, dragOver, installing)}
    ${renderProfilesBar(profiles, options.activeProfileId, busy || installing)}
    ${renderConflictsCard(conflicts)}
    ${list.warnings.length ? `<details class="mod-warning"><summary>${esc(t('Check your mod folders.'))}</summary>
      ${list.warnings.map(warning => `<bdi class="mod-path">${esc(warning)}</bdi>`).join('')}</details>` : ''}
    <section class="card">
      ${row(t('Native mods'), { kind: 'native' }, !disabled, list.noMods ? 'LARP_NO_MODS=1' : '', list.noMods)}
      ${native || `<p class="setting-desc">${esc(t('Select the game folder and vodka.exe.'))}</p>`}
      ${list.mods.length === 0 ? `<p class="setting-desc">${esc(t('No native mods found.'))}</p>` : ''}
      <div class="mod-head">
        <div><strong>${esc(t('Extra mods folder'))}</strong>
          <p class="setting-desc">${esc(t('Optional. Mods here load first.'))}</p>
          ${extra && !list.folders.some(f => f.path === extra) ? `<bdi class="mod-path" dir="ltr">${esc(extra)}</bdi>` : ''}
        </div>
        <div class="mod-buttons">
          ${extra ? `<button id="mods-clear" class="btn sm" data-action="mods-clear" ${busy ? 'disabled' : ''}>${esc(t('Clear'))}</button>` : ''}
          <button id="mods-browse" class="btn sm" data-action="mods-browse" ${busy ? 'disabled' : ''}>${esc(t('Browse'))}</button>
        </div>
      </div>
    </section>
    ${visePanel}
    <div class="mod-head"><p class="setting-desc">${esc(t('Check the console for mods that failed to load.'))}</p>
      <button class="btn sm" data-tab="Console">${esc(t('Console'))}</button></div>
  </div>`
}
