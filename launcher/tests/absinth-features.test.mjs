import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { launchFields } from '../src/controls.ts'
import { getLanguage, LAUNCHER_LANGUAGES, setLanguage, t } from '../src/i18n.ts'
import { PALETTE_PRESETS } from '../src/palette.ts'

registerHooks({
  resolve(specifier, context, next) {
    const local = [
      './i18n',
      './controls',
      './ui',
      './palette',
      './photos',
      './sessionHistory',
      './graphicsProfiles',
      './achievements',
    ]
    return next(
      specifier.startsWith('./locales/') || local.includes(specifier)
        ? specifier + '.ts'
        : specifier,
      context,
    )
  },
})

const { backendText } = await import('../src/backend-text.ts')
const { esc, renderSwitch } = await import('../src/ui.ts')
const {
  photoMimeType,
  photoCacheKey,
  revokeStalePhotoUrls,
  clearAllPhotoUrls,
  copyPhotoToClipboard,
  renderPhotos,
} = await import('../src/photos.ts')
const { formatSessionTags, renderSessionHistoryCard } = await import('../src/sessionHistory.ts')
const {
  graphicsProfileDisplayName,
  renderQuickGraphicsProfiles,
  renderGraphicsProfilesSection,
} = await import('../src/graphicsProfiles.ts')
const { playAchievementChime, renderAchievements } = await import('../src/achievements.ts')

const read = file => readFileSync(new URL(file, import.meta.url), 'utf8')
const mainSource = read('../src/main.ts')
const mainAst = ts.createSourceFile('main.ts', mainSource, ts.ScriptTarget.Latest, true)
const languages = LAUNCHER_LANGUAGES.map(([code]) => code).filter(code => !['en', 'auto'].includes(code))

function compileMainFunctions(names, extra = '') {
  const nodes = mainAst.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  assert.equal(nodes.length, names.length, `Missing functions from main.ts: ${names.join(', ')}`)
  return ts.transpileModule(nodes.map(n => n.getText(mainAst)).join('\n') + extra, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText
}

function createFakeDialogElement() {
  const state = {
    className: '',
    innerHTML: '',
    attrs: new Map(),
    open: false,
    removed: false,
    focused: false,
    onclose: null,
    setAttribute(k, v) {
      this.attrs.set(k, v)
    },
    getAttribute(k) {
      return this.attrs.get(k) ?? null
    },
    showModal() {
      this.open = true
    },
    close() {
      this.open = false
      this.onclose?.()
    },
    remove() {
      this.removed = true
    },
    focus() {
      this.focused = true
    },
    querySelector(selector) {
      if (selector === '#gfx-profile-name-input' || selector === '#gfx-rename-input') {
        const match = this.innerHTML.match(/value="([^"]*)"/)
        if (!this._input) {
          this._input = {
            value: match ? match[1] : '',
            focused: false,
            selected: false,
            oninput: null,
            onkeydown: null,
            focus() { this.focused = true },
            select() { this.selected = true },
          }
        }
        return this._input
      }
      if (selector === '#gfx-include-display') {
        if (!this._includeDisplay) this._includeDisplay = { checked: false }
        return this._includeDisplay
      }
      if (selector === '[data-dialog-cancel]') {
        if (!this._cancel) this._cancel = { onclick: null, focus() {} }
        return this._cancel
      }
      if (selector === '[data-dialog-submit]') {
        if (!this._submit) {
          const disabled = /data-dialog-submit[^>]*\bdisabled\b/.test(this.innerHTML)
          this._submit = { disabled, onclick: null, click() { if (!this.disabled) this.onclick?.() } }
        }
        return this._submit
      }
      return null
    },
  }
  return state
}

test('Photo Gallery renders grid items, resolution badges, dates, empty & disabled-export states, two-step delete, and lightbox', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const disabledEmpty = renderPhotos({
    payload: { folder: 'X:\\Isolated\\7952987A\\Photos', photos: [] },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    lightboxFile: null,
    urls: new Map(),
    photoExportEnabled: false,
  })
  assert.ok(disabledEmpty.includes('No photos exported yet'))
  assert.ok(disabledEmpty.includes('No photos in your gallery yet'))
  assert.ok(disabledEmpty.includes('In-Game Photo Export is currently off'))
  assert.ok(disabledEmpty.includes('data-action="photos-enable-export"'))
  assert.ok(disabledEmpty.includes('data-action="open-photos-folder"'))
  assert.ok(disabledEmpty.includes('data-action="photos-refresh"'))

  const samplePhotos = [
    {
      fileName: 'photo_20261213_210500.jpg',
      sizeBytes: 2_621_440,
      width: 3440,
      height: 1440,
      modifiedAt: 1_765_660_000,
      createdAt: 1_765_660_000,
    },
    {
      fileName: 'photo_20261213_200000.png',
      sizeBytes: 1_048_576,
      width: 1920,
      height: 1080,
      modifiedAt: 1_765_650_000,
      createdAt: 1_765_650_000,
    },
  ]
  const urls = new Map([['photo_20261213_210500.jpg', 'blob:photo-1']])

  const gridHtml = renderPhotos({
    payload: { folder: 'X:\\Isolated\\7952987A\\Photos', photos: samplePhotos },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    lightboxFile: null,
    urls,
    photoExportEnabled: true,
  })
  assert.ok(!gridHtml.includes('photos-enable-export'))
  assert.ok(gridHtml.includes('2 photos'))
  assert.ok(gridHtml.includes('3440×1440'))
  assert.ok(gridHtml.includes('1920×1080'))
  assert.ok(gridHtml.includes('2.5 MiB'))
  assert.ok(gridHtml.includes('src="blob:photo-1"'))
  assert.ok(gridHtml.includes('data-photo-placeholder="photo_20261213_200000.png"'))
  assert.ok(gridHtml.includes('data-photo-copy="photo_20261213_210500.jpg"'))
  assert.ok(gridHtml.includes('data-photo-delete="photo_20261213_210500.jpg"'))
  assert.match(gridHtml, /<span>[A-Za-z0-9,.: ]+\d{4}[^<]*<\/span>/)

  // Two-step delete confirmation renders Confirm delete + Cancel without deleting prematurely.
  const confirmHtml = renderPhotos({
    payload: { folder: 'X:\\Isolated\\7952987A\\Photos', photos: samplePhotos },
    loading: false,
    busyFile: null,
    confirmDelete: 'photo_20261213_210500.jpg',
    lightboxFile: null,
    urls,
    photoExportEnabled: true,
  })
  assert.ok(confirmHtml.includes('data-photo-confirm-delete="photo_20261213_210500.jpg"'))
  assert.ok(confirmHtml.includes('data-photo-cancel-delete="1"'))
  assert.ok(confirmHtml.includes('Confirm delete'))

  // Lightbox dialog renders modal semantics, metadata tags, prev/next, copy, and delete buttons.
  const lightboxHtml = renderPhotos({
    payload: { folder: 'X:\\Isolated\\7952987A\\Photos', photos: samplePhotos },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    lightboxFile: 'photo_20261213_210500.jpg',
    urls,
    photoExportEnabled: true,
  })
  assert.match(lightboxHtml, /id="photo-lightbox"[^>]*role="dialog"[^>]*aria-modal="true"/)
  assert.ok(lightboxHtml.includes('1 / 2'))
  assert.ok(lightboxHtml.includes('data-photo-lightbox-img="photo_20261213_210500.jpg"'))
  assert.ok(lightboxHtml.includes('id="photo-lightbox-prev"'))
  assert.ok(lightboxHtml.includes('id="photo-lightbox-next"'))
  assert.ok(lightboxHtml.includes('id="photo-lightbox-close"'))
  assert.ok(lightboxHtml.includes('<span class="runtime-tag" dir="ltr">3440×1440</span>'))
  assert.ok(lightboxHtml.includes('<span class="runtime-tag" dir="ltr">2.5 MiB</span>'))

  // MIME helper and URL cache lifecycle revoke stale/removed URLs cleanly.
  assert.equal(photoMimeType('shot.jpg'), 'image/jpeg')
  assert.equal(photoMimeType('shot.PNG'), 'image/png')
  assert.equal(photoMimeType('shot.webp'), 'image/webp')
  assert.equal(photoMimeType('shot.bmp'), 'image/bmp')
  const revoked = []
  const prevURL = globalThis.URL
  globalThis.URL = { revokeObjectURL: u => revoked.push(u) }
  try {
    const cache = new Map([
      ['a.jpg', { key: photoCacheKey('F', samplePhotos[0]).replace(samplePhotos[0].fileName, 'a.jpg'), url: 'blob:a', blob: {} }],
      [samplePhotos[0].fileName, { key: photoCacheKey('F', samplePhotos[0]), url: 'blob:keep', blob: {} }],
    ])
    revokeStalePhotoUrls(cache, { folder: 'F', photos: [samplePhotos[0]] })
    assert.deepEqual(revoked.splice(0), ['blob:a'])
    assert.equal(cache.has('a.jpg'), false)
    assert.equal(cache.has(samplePhotos[0].fileName), true)
    clearAllPhotoUrls(cache)
    assert.deepEqual(revoked.splice(0), ['blob:keep'])
    assert.equal(cache.size, 0)
  } finally {
    globalThis.URL = prevURL
  }

  // Clipboard copy falls back to Tauri CF_HDROP command when ClipboardItem is unavailable,
  // and uses navigator.clipboard.write when PNG blob + ClipboardItem exist.
  const fallbacks = []
  await copyPhotoToClipboard('shot.jpg', undefined, async name => fallbacks.push(name))
  assert.deepEqual(fallbacks, ['shot.jpg'])

  const written = []
  const prevNav = Object.getOwnPropertyDescriptor(globalThis, 'navigator')
  const prevClipboardItem = globalThis.ClipboardItem
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: { clipboard: { write: async items => written.push(items) } },
  })
  globalThis.ClipboardItem = class ClipboardItem {
    constructor(data) { this.data = data }
  }
  try {
    const pngBlob = { type: 'image/png' }
    await copyPhotoToClipboard('shot.png', pngBlob, async () => assert.fail('unexpected fallback'))
    assert.equal(written.length, 1)
    assert.equal(await written[0][0].data['image/png'], pngBlob)
  } finally {
    if (prevNav) Object.defineProperty(globalThis, 'navigator', prevNav)
    else delete globalThis.navigator
    if (prevClipboardItem !== undefined) globalThis.ClipboardItem = prevClipboardItem
    else delete globalThis.ClipboardItem
  }

  // VM-sandboxed deletePhotoFile & stepPhotoLightbox advance/close lightbox safely.
  const calls = []
  const notices = []
  const vmState = {
    config: { paths: { dataDir: 'X:\\Isolated' } },
    tab: 'Photos',
    photosPayload: { folder: 'X:\\Isolated\\7952987A\\Photos', photos: samplePhotos },
    photoBusyFile: null,
    photoConfirmDelete: 'photo_20261213_210500.jpg',
    photoLightboxFile: 'photo_20261213_210500.jpg',
    photoCache: new Map(),
    photoLoadGeneration: 0,
    revokeStalePhotoUrls,
    loadMissingPhotoBlobs: async () => {},
    renderPane() { calls.push('renderPane') },
    el: id => (id === 'topbar-meta' ? { textContent: '' } : null),
    getTopbarSubtitle: () => '1 photo',
    t,
    setNotice: (msg, err = false) => notices.push([msg, err]),
    async invoke(command, args) {
      calls.push([command, args.fileName])
      return { folder: 'X:\\Isolated\\7952987A\\Photos', photos: [samplePhotos[1]] }
    },
  }
  runInNewContext(compileMainFunctions(['deletePhotoFile', 'stepPhotoLightbox']), vmState)
  vmState.stepPhotoLightbox(1)
  assert.equal(vmState.photoLightboxFile, 'photo_20261213_200000.png')
  assert.equal(vmState.photoConfirmDelete, null)
  await vmState.deletePhotoFile('photo_20261213_200000.png')
  assert.equal(vmState.photoBusyFile, null)
  assert.equal(vmState.photosPayload.photos.length, 1)
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'delete_photo' && c[1] === 'photo_20261213_200000.png'))
  assert.deepEqual(notices, [['Deleted photo “photo_20261213_200000.png”.', false]])
})

test('Session Performance History renders all 7 metrics, A/B deltas, empty state, and clear confirmation', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const emptyHtml = renderSessionHistoryCard({
    records: [],
    compareOpen: false,
    baseId: null,
    targetId: null,
    confirmClear: false,
    busy: false,
  })
  assert.ok(emptyHtml.includes('Last session'))
  assert.ok(emptyHtml.includes('No game sessions recorded yet. Performance metrics appear here after playing.'))

  const sessionA = {
    id: 'sess-a',
    pid: 1001,
    startedAt: 1_765_600_000,
    endedAt: 1_765_601_800,
    durationSecs: 1800,
    frames: 108_000,
    avgFps: 60.0,
    avgFrameMs: 16.7,
    low1Fps: 45.2,
    low01Fps: 36.4,
    p95Ms: 21.5,
    p95Fps: 46.5,
    p99Ms: 26.8,
    p99Fps: 37.3,
    hitchCount: 12,
    vramPeakMb: 7420,
    settings: {
      console: 'series-x',
      resolution: '3440x1440',
      ultrawide: true,
      upscaler: 'dlss',
      upscalerMode: 'quality',
      frameGeneration: 'default',
      displaySync: 'vrr',
      textureDetail: 'full',
      profileName: 'Max Visual Quality',
    },
  }
  const sessionB = {
    id: 'sess-b',
    pid: 1002,
    startedAt: 1_765_650_000,
    endedAt: 1_765_652_400,
    durationSecs: 2400,
    frames: 192_000,
    avgFps: 80.0,
    avgFrameMs: 12.5,
    low1Fps: 62.5,
    low01Fps: 50.0,
    p95Ms: 16.0,
    p95Fps: 62.5,
    p99Ms: 19.5,
    p99Fps: 51.3,
    hitchCount: 3,
    vramPeakMb: 6200,
    settings: {
      console: 'series-s',
      resolution: '3440x1440',
      ultrawide: true,
      upscaler: 'dlss',
      upscalerMode: 'balanced',
      frameGeneration: 'default',
      displaySync: 'vrr',
      textureDetail: '1 level down',
      profileName: '8 GB Smooth',
    },
  }

  const tags = formatSessionTags(sessionB.settings)
  assert.deepEqual(tags, ['8 GB Smooth', 'Series S', '3440×1440', 'Ultrawide', 'DLSS Balanced', 'Tex −1'])

  const cardHtml = renderSessionHistoryCard({
    records: [sessionB, sessionA],
    compareOpen: false,
    baseId: sessionA.id,
    targetId: sessionB.id,
    confirmClear: false,
    busy: false,
  })
  for (const label of ['Avg FPS', '1% Low', '0.1% Low', 'p95', 'p99', 'Hitches', 'VRAM Peak MB']) {
    assert.ok(cardHtml.includes(`<dt>${label}</dt>`), `missing metric ${label}`)
  }
  assert.ok(cardHtml.includes('80.0'))
  assert.ok(cardHtml.includes('12.5 ms'))
  assert.ok(cardHtml.includes('62.5'))
  assert.ok(cardHtml.includes('50.0'))
  assert.ok(cardHtml.includes('16.0 ms'))
  assert.ok(cardHtml.includes('19.5 ms'))
  assert.ok(cardHtml.includes('6,200 MB') || cardHtml.includes('6200 MB'))
  assert.ok(cardHtml.includes('id="session-compare-btn"'))
  assert.ok(cardHtml.includes('id="session-clear-btn"'))

  // A/B comparison panel renders Baseline (A), Target (B), all 7 metric rows, and color-coded deltas.
  const compareHtml = renderSessionHistoryCard({
    records: [sessionB, sessionA],
    compareOpen: true,
    baseId: sessionA.id,
    targetId: sessionB.id,
    confirmClear: false,
    busy: false,
  })
  assert.ok(compareHtml.includes('id="session-compare-panel"'))
  assert.ok(compareHtml.includes('id="session-base-select"'))
  assert.ok(compareHtml.includes('id="session-target-select"'))
  assert.ok(compareHtml.includes('Baseline (A)'))
  assert.ok(compareHtml.includes('Target (B)'))
  assert.ok(compareHtml.includes('Delta (B − A)'))
  // All 7 improvements from A -> B should show is-better deltas (+20.0 FPS, -5.5 ms, -9 hitches, -1220 MB).
  assert.equal((compareHtml.match(/class="sh-delta is-better"/g) ?? []).length, 7)
  assert.ok(compareHtml.includes('+20.0 FPS'))
  assert.ok(compareHtml.includes('−5.5 ms'))

  // Reversing Baseline and Target produces is-worse deltas.
  const reversedHtml = renderSessionHistoryCard({
    records: [sessionB, sessionA],
    compareOpen: true,
    baseId: sessionB.id,
    targetId: sessionA.id,
    confirmClear: false,
    busy: false,
  })
  assert.equal((reversedHtml.match(/class="sh-delta is-worse"/g) ?? []).length, 7)

  // Clear confirmation renders Confirm clear + Cancel and executes session_history_clear.
  const clearConfirmHtml = renderSessionHistoryCard({
    records: [sessionB],
    compareOpen: false,
    baseId: null,
    targetId: null,
    confirmClear: true,
    busy: false,
  })
  assert.ok(clearConfirmHtml.includes('id="session-clear-confirm"'))
  assert.ok(clearConfirmHtml.includes('data-action="session-clear-cancel"'))

  const clearedCalls = []
  const notices = []
  const vmState = {
    config: { paths: { dataDir: 'X:\\Isolated' } },
    tab: 'Play',
    sessionHistory: [sessionB, sessionA],
    sessionHistoryCompareOpen: true,
    sessionHistoryConfirmClear: true,
    sessionHistoryBaseId: sessionA.id,
    sessionHistoryTargetId: sessionB.id,
    sessionHistoryBusy: false,
    updateSessionHistoryCard() {},
    t,
    setNotice(text, error = false) { notices.push([text, error]) },
    async invoke(cmd) {
      clearedCalls.push(cmd)
    },
  }
  runInNewContext(compileMainFunctions(['clearSessionHistory']), vmState)
  await vmState.clearSessionHistory()
  assert.deepEqual(clearedCalls, ['session_history_clear'])
  assert.equal(vmState.sessionHistory.length, 0)
  assert.equal(vmState.sessionHistoryCompareOpen, false)
  assert.equal(vmState.sessionHistoryConfirmClear, false)
  assert.deepEqual(notices, [['Cleared session performance history.', false]])
})

test('One-Click Graphics Profiles render presets (including German Max Bildqualität), flush before apply, and manage save/rename/delete dialogs', async () => {
  globalThis.document = { documentElement: {} }
  const profiles = [
    { id: '8gb-smooth', name: '8 GB Smooth', builtin: true, createdAt: null, launch: {}, settings: {} },
    { id: 'max-quality', name: 'Max Visual Quality', builtin: true, createdAt: null, launch: {}, settings: {} },
    { id: 'balanced-vrr', name: 'Balanced VRR + FG', builtin: true, createdAt: null, launch: {}, settings: {} },
    { id: 'custom-uw', name: 'Ultrawide RT', builtin: false, createdAt: 1_765_600_000, launch: {}, settings: {} },
  ]

  await setLanguage('en', null)
  const enBar = renderGraphicsProfilesSection(profiles, '8gb-smooth', false)
  assert.ok(enBar.includes('8 GB Smooth'))
  assert.ok(enBar.includes('Max Visual Quality'))
  assert.ok(enBar.includes('Balanced VRR + FG'))
  assert.ok(enBar.includes('Ultrawide RT'))
  assert.ok(enBar.includes('id="gfx-save-current"'))
  assert.ok(enBar.includes('data-gfx-apply="8gb-smooth"'))
  assert.match(enBar, /data-gfx-apply="8gb-smooth"[^>]*aria-pressed="true"/)
  // Built-ins have no rename/delete buttons; custom profiles do.
  assert.ok(!enBar.includes('data-gfx-rename="8gb-smooth"'))
  assert.ok(!enBar.includes('data-gfx-delete="max-quality"'))
  assert.ok(enBar.includes('data-gfx-rename="custom-uw"'))
  assert.ok(enBar.includes('data-gfx-delete="custom-uw"'))

  const quickBar = renderQuickGraphicsProfiles(profiles, 'balanced-vrr', false)
  assert.ok(quickBar.includes('class="gfx-quick-bar"'))
  assert.match(quickBar, /data-gfx-apply="balanced-vrr"[^>]*aria-pressed="true"/)

  await setLanguage('de', null)
  assert.equal(graphicsProfileDisplayName(profiles[1]), 'Max Bildqualität')
  const deBar = renderGraphicsProfilesSection(profiles, 'max-quality', false)
  assert.ok(deBar.includes('Max Bildqualität'))
  assert.ok(deBar.includes('8 GB Flüssig'))
  assert.ok(deBar.includes('Ausgewogen VRR + FG'))

  // Test applyGraphicsProfile flushes pending writes BEFORE invoking graphics_profile_apply,
  // and test save / rename / delete dialogs.
  await setLanguage('en', null)
  const events = []
  const dialogs = []
  const vmDoc = {
    documentElement: {},
    querySelector: () => null,
    createElement: tag => {
      assert.equal(tag, 'dialog')
      const d = createFakeDialogElement()
      dialogs.push(d)
      return d
    },
  }
  const vmState = {
    document: vmDoc,
    app: { append() {} },
    config: { paths: { dataDir: 'X:\\Isolated' }, launch: { activeGraphicsProfile: null, console: 'series-x' } },
    values: { upscaler_mode: 'quality' },
    pendingSettingWrites: { texture_detail: 'full' },
    tab: 'Settings',
    settingsTab: 'graphics',
    graphicsProfiles: [...profiles],
    graphicsProfilesBusy: false,
    updateInstalling: false,
    settingsRequest: 0,
    isBusyProcess: () => false,
    updateQuickGraphics() {},
    drawSettingsTabContent() { events.push('drawSettings') },
    updateChrome() {},
    saveConfig: async () => { events.push('saveConfig') },
    flashSaved: msg => events.push(['flash', msg]),
    setNotice: (msg, err = false) => events.push(['notice', msg, err]),
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    graphicsProfileDisplayName,
    async flushPendingWrites() {
      events.push('flushPendingWrites')
    },
    async invoke(cmd, args) {
      events.push(['invoke', cmd, args])
      if (cmd === 'graphics_profile_apply') {
        return {
          profileId: '8gb-smooth',
          profileName: '8 GB Smooth',
          launch: { activeGraphicsProfile: '8gb-smooth', console: 'series-s' },
          settings: { upscaler: 'dlss', upscaler_mode: 'balanced' },
        }
      }
      if (cmd === 'graphics_profile_save') {
        return [...vmState.graphicsProfiles, { id: 'custom-new', name: args.name, builtin: false, createdAt: 1, launch: {}, settings: args.settings }]
      }
      if (cmd === 'graphics_profile_rename') {
        return vmState.graphicsProfiles.map(p => (p.id === args.id ? { ...p, name: args.newName } : p))
      }
      if (cmd === 'graphics_profile_delete') {
        return vmState.graphicsProfiles.filter(p => p.id !== args.id)
      }
      return null
    },
  }
  runInNewContext(
    compileMainFunctions([
      'applyGraphicsProfile',
      'showSaveGraphicsProfileDialog',
      'showRenameGraphicsProfileDialog',
      'showDeleteGraphicsProfileDialog',
    ]),
    vmState,
  )

  await vmState.applyGraphicsProfile('8gb-smooth')
  const flushIdx = events.indexOf('flushPendingWrites')
  const invokeIdx = events.findIndex(e => Array.isArray(e) && e[0] === 'invoke' && e[1] === 'graphics_profile_apply')
  assert.ok(flushIdx !== -1 && invokeIdx !== -1 && flushIdx < invokeIdx, 'flushPendingWrites must run before graphics_profile_apply')
  assert.equal(vmState.config.launch.activeGraphicsProfile, '8gb-smooth')
  assert.equal(vmState.values.upscaler_mode, 'balanced')

  // Save dialog creates a custom profile and sets it active.
  vmState.showSaveGraphicsProfileDialog()
  const saveDialog = dialogs.at(-1)
  assert.equal(saveDialog.open, true)
  const saveInput = saveDialog.querySelector('#gfx-profile-name-input')
  const saveSubmit = saveDialog.querySelector('[data-dialog-submit]')
  assert.equal(saveSubmit.disabled, true)
  saveInput.value = 'My 3440x1440'
  saveInput.oninput()
  assert.equal(saveSubmit.disabled, false)
  await saveSubmit.onclick()
  assert.equal(vmState.config.launch.activeGraphicsProfile, 'custom-new')
  assert.ok(vmState.graphicsProfiles.some(p => p.name === 'My 3440x1440'))

  // Rename dialog rejects empty/unchanged name and renames custom profile.
  const custom = vmState.graphicsProfiles.find(p => p.id === 'custom-new')
  vmState.showRenameGraphicsProfileDialog(custom)
  const renameDialog = dialogs.at(-1)
  const renameInput = renameDialog.querySelector('#gfx-rename-input')
  const renameSubmit = renameDialog.querySelector('[data-dialog-submit]')
  assert.equal(renameSubmit.disabled, true)
  renameInput.value = 'My 3440x1440 Smooth'
  renameInput.oninput()
  assert.equal(renameSubmit.disabled, false)
  await renameSubmit.onclick()
  assert.ok(vmState.graphicsProfiles.some(p => p.id === 'custom-new' && p.name === 'My 3440x1440 Smooth'))

  // Delete dialog removes custom profile and clears activeGraphicsProfile.
  vmState.showDeleteGraphicsProfileDialog(vmState.graphicsProfiles.find(p => p.id === 'custom-new'))
  const delDialog = dialogs.at(-1)
  await delDialog.querySelector('[data-dialog-submit]').onclick()
  assert.equal(vmState.graphicsProfiles.some(p => p.id === 'custom-new'), false)
  assert.equal(vmState.config.launch.activeGraphicsProfile, null)
})

test('Achievements Polish renders unlock sound toggle, test sound, export/restore buttons, and restore confirmation dialog', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const soundField = launchFields.find(f => f.key === 'achievementSound')
  assert.ok(soundField)
  assert.equal(soundField.control, 'toggle')
  assert.equal(soundField.label, 'Unlock sound')

  const payload = {
    unlockedCount: 2,
    totalCount: 55,
    earnedGamerscore: 50,
    totalGamerscore: 1000,
    items: [
      {
        index: 0, xboxId: 1, maxProgress: 1, gamerscore: 25, tier: 'bronze', secret: false,
        titleEn: 'First Step', descEn: 'Start the game.',
        titleDe: 'Erster Schritt', descDe: 'Starte das Spiel.',
        progress: 1, percent: 100, unlocked: true, unlockedAt: 1_765_600_000,
      },
    ],
  }

  const htmlOn = renderAchievements(payload, {
    filter: 'all',
    query: '',
    showSecrets: false,
    peeked: new Set(),
    soundEnabled: true,
    backupBusy: false,
  })
  assert.ok(htmlOn.includes('id="option-achievementSound"'))
  assert.ok(htmlOn.includes('data-option="achievementSound"'))
  assert.match(htmlOn, /id="option-achievementSound"[^>]*checked/)
  assert.ok(htmlOn.includes('id="ach-test-sound"'))
  assert.ok(htmlOn.includes('data-action="ach-test-sound"'))
  assert.ok(htmlOn.includes('id="ach-export"'))
  assert.ok(htmlOn.includes('data-action="ach-export"'))
  assert.ok(htmlOn.includes('id="ach-import"'))
  assert.ok(htmlOn.includes('data-action="ach-import"'))

  const htmlOffBusy = renderAchievements(payload, {
    filter: 'all',
    query: '',
    showSecrets: false,
    peeked: new Set(),
    soundEnabled: false,
    backupBusy: true,
  })
  assert.doesNotMatch(htmlOffBusy, /id="option-achievementSound"[^>]*checked/)
  assert.match(htmlOffBusy, /id="ach-export"[^>]*disabled/)
  assert.match(htmlOffBusy, /id="ach-import"[^>]*disabled/)

  // Web Audio chime preview works when AudioContext exists and returns false when absent.
  const prevWindow = globalThis.window
  globalThis.window = {}
  try {
    assert.equal(await playAchievementChime(), false)
    const freqs = []
    let closed = false
    globalThis.window = {
      setTimeout: fn => fn(),
      AudioContext: class {
        constructor() {
          this.state = 'suspended'
          this.currentTime = 0
          this.destination = {}
        }
        async resume() { this.state = 'running' }
        async close() { closed = true }
        createGain() {
          return {
            gain: { setValueAtTime() {}, linearRampToValueAtTime() {}, exponentialRampToValueAtTime() {} },
            connect() {},
          }
        }
        createOscillator() {
          return {
            type: 'sine',
            frequency: { setValueAtTime: f => freqs.push(f) },
            connect() {},
            start() {},
            stop() {},
          }
        }
      },
    }
    assert.equal(await playAchievementChime(), true)
    assert.deepEqual(freqs, [493.88, 987.77, 659.25, 1318.51, 987.77])
    assert.equal(closed, true)
  } finally {
    globalThis.window = prevWindow
  }

  // Export & Restore backup IPC flows + confirmation dialog mentioning achievements.json.bak.
  const calls = []
  const notices = []
  const dialogs = []
  const vmState = {
    document: {
      documentElement: {},
      querySelector: () => null,
      createElement: () => {
        const d = createFakeDialogElement()
        dialogs.push(d)
        return d
      },
    },
    app: { append() {} },
    config: { paths: { dataDir: 'X:\\Isolated\\Data' } },
    tab: 'Achievements',
    achievements: payload,
    achievementsBackupBusy: false,
    updateInstalling: false,
    isBusyProcess: () => false,
    renderPane() {},
    updateChrome() {},
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    setNotice: (msg, err = false) => notices.push([msg, err]),
    save: async opts => {
      calls.push(['dialog_save', opts.defaultPath])
      return 'X:\\Isolated\\absinth-achievements-backup.json'
    },
    open: async opts => {
      calls.push(['dialog_open', [...opts.filters[0].extensions]])
      return 'X:\\Isolated\\absinth-achievements-backup.json'
    },
    async invoke(cmd, args) {
      calls.push([cmd, args ? { ...args } : undefined])
      if (cmd === 'import_achievements') {
        return { ...payload, unlockedCount: 5, earnedGamerscore: 120 }
      }
      return undefined
    },
  }
  runInNewContext(compileMainFunctions(['exportAchievementsBackup', 'importAchievementsBackup']), vmState)

  await vmState.exportAchievementsBackup()
  assert.deepEqual(calls.splice(0), [
    ['dialog_save', 'absinth-achievements-backup.json'],
    ['export_achievements', { dataDir: 'X:\\Isolated\\Data', destination: 'X:\\Isolated\\absinth-achievements-backup.json' }],
  ])

  await vmState.importAchievementsBackup()
  assert.equal(dialogs.length, 1)
  assert.ok(dialogs[0].innerHTML.includes('achievements.json.bak'))
  await dialogs[0].querySelector('[data-dialog-submit]').onclick()
  assert.deepEqual(calls.splice(0), [
    ['dialog_open', ['json']],
    ['import_achievements', { dataDir: 'X:\\Isolated\\Data', source: 'X:\\Isolated\\absinth-achievements-backup.json' }],
  ])
  assert.equal(vmState.achievements.unlockedCount, 5)
  assert.deepEqual(notices.at(-1), ['Restored achievements backup.', false])
})

test('Absinth guardrails: #9d4edd accent, no Fluxer/Ko-fi buttons, zero VODKA regressions, and synced version', async () => {
  // 1. #9d4edd purple accent preserved in theme.css, palette.ts, and launcher process.rs.
  const themeCss = read('../src/theme.css')
  assert.match(themeCss, /:root,\s*:root\[data-theme="ember"\]\s*\{[^}]*--accent:\s*#9d4edd;/s)
  const ember = PALETTE_PRESETS.find(p => p.id === 'ember')
  assert.equal(ember?.tokens.accent, '#9d4edd')
  const processRs = read('../src-tauri/src/process.rs')
  assert.ok(processRs.includes('accent=#9d4edd'))

  // 2. Version stays synced across workspace manifests, launcher config, and shell UI.
  const rootCargo = read('../../Cargo.toml')
  const tauriCargo = read('../src-tauri/Cargo.toml')
  const pkgJson = JSON.parse(read('../package.json'))
  const tauriConf = JSON.parse(read('../src-tauri/tauri.conf.json'))
  const version = pkgJson.version
  assert.match(version, /^\d+\.\d+\.\d+$/)
  const escapedVersion = version.replace(/\./g, '\\.')
  assert.match(rootCargo, new RegExp(`^version\\s*=\\s*"${escapedVersion}"`, 'm'))
  assert.match(tauriCargo, new RegExp(`^version\\s*=\\s*"${escapedVersion}"`, 'm'))
  assert.equal(tauriConf.version, version)
  assert.equal(tauriConf.productName, 'Absinth')

  // 3. No Fluxer or Ko-fi buttons/links in main.ts shell.
  assert.doesNotMatch(mainSource, /fluxer|ko-fi|kofi\.com/i)
  const mountShellFn = mainAst.statements.find(n => ts.isFunctionDeclaration(n) && n.name?.text === 'mountShell').getText(mainAst)
  assert.doesNotMatch(mountShellFn, /fluxer|kofi|ko-fi/i)
  assert.ok(mountShellFn.includes('Absinth'))
  assert.ok(mountShellFn.includes('based on VODKA'))
  assert.ok(mountShellFn.includes(`v${version}`))

  // 4. Zero "VODKA" branding regressions in user-facing UI strings across all 12 locales.
  globalThis.document = { documentElement: {} }
  for (const file of ['../src/photos.ts', '../src/coop.ts', '../src/sessionHistory.ts', '../src/graphicsProfiles.ts', '../src/achievements.ts']) {
    assert.doesNotMatch(read(file), /\bVODKA\b/)
  }
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    assert.ok(!t('VODKA v{0} is up to date.', version).includes('VODKA'), code)
    assert.ok(t('VODKA v{0} is up to date.', version).includes('Absinth'), code)
    assert.ok(!backendText(`Downloading VODKA v${version}…`).includes('VODKA'), code)
  }
  await setLanguage('en', null)
})

test('Co-op tab renders modes, LAN endpoint, port validation, and German translations', async () => {
  const { coopModeBadge, formatCoopHostEndpoint, renderCoop, sanitizeCoopPort } = await import('../src/coop.ts')
  assert.equal(coopModeBadge('off'), '')
  assert.equal(coopModeBadge('host'), 'HOST')
  assert.equal(coopModeBadge('join'), 'JOIN')
  assert.equal(coopModeBadge('loopback'), 'TEST')

  assert.equal(sanitizeCoopPort('27060'), 27060)
  assert.equal(sanitizeCoopPort('65535'), 65535)
  assert.equal(sanitizeCoopPort('0', 27060), 27060)
  assert.equal(sanitizeCoopPort('70000', 27060), 27060)
  assert.equal(sanitizeCoopPort('abc', 27060), 27060)

  assert.equal(formatCoopHostEndpoint('192.168.1.42', 27060), '192.168.1.42:27060')
  assert.equal(formatCoopHostEndpoint(null, 27061), '127.0.0.1:27061')

  const baseLaunch = {
    coopMode: 'off',
    coopAddr: '192.168.1.99',
    coopPort: 27060,
    coopName: 'Lucia',
    coopSyncWorld: true,
    coopHud: true,
  }

  await setLanguage('en', null)
  const offHtml = renderCoop({ launch: baseLaunch, localIp: '192.168.1.42', ready: true, busy: false, running: false })
  assert.ok(offHtml.includes('Co-op is turned off'))
  assert.ok(!offHtml.includes('data-coop-field="coopPort"'))

  const hostHtml = renderCoop({
    launch: { ...baseLaunch, coopMode: 'host' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
  })
  assert.ok(hostHtml.includes('192.168.1.42:27060'))
  assert.ok(hostHtml.includes('data-action="coop-copy-endpoint"'))
  assert.ok(!hostHtml.includes('data-coop-field="coopAddr"'))
  assert.ok(hostHtml.includes('Play Co-op'))

  const joinHtml = renderCoop({
    launch: { ...baseLaunch, coopMode: 'join' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
  })
  assert.ok(joinHtml.includes('data-coop-field="coopAddr"'))
  assert.ok(joinHtml.includes('192.168.1.99'))
  assert.ok(!joinHtml.includes('data-action="coop-copy-endpoint"'))

  await setLanguage('de', null)
  const loopDeHtml = renderCoop({
    launch: { ...baseLaunch, coopMode: 'loopback' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
  })
  assert.ok(loopDeHtml.includes('Solo-Loopback-Test auf UDP 27060'))
  assert.ok(loopDeHtml.includes('Koop starten'))
  assert.ok(loopDeHtml.includes('Zeit &amp; Wetter synchronisieren'))
  await setLanguage('en', null)
})

test('Co-op Connection Test, Host Firewall helper, and Play-tab Co-op banner render and wire Tauri commands cleanly', async () => {
  globalThis.document = { documentElement: {} }
  const { renderCoop, renderCoopPlayBanner, sanitizeCoopPort } = await import('../src/coop.ts')
  const baseLaunch = {
    coopMode: 'off',
    coopAddr: '192.168.1.99',
    coopPort: 27060,
    coopName: 'Lucia',
    coopSyncWorld: true,
    coopHud: true,
  }

  await setLanguage('en', null)

  // 1. Host mode exposes Allow in Firewall button + success / cancel / failure inline badges,
  //    and hides the Join Test Connection row.
  const hostIdle = renderCoop({
    launch: { ...baseLaunch, coopMode: 'host' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
  })
  assert.ok(hostIdle.includes('id="coop-firewall-btn"'))
  assert.ok(hostIdle.includes('data-action="coop-allow-firewall"'))
  assert.ok(hostIdle.includes('Allow in Firewall'))
  assert.ok(!hostIdle.includes('id="coop-ping-btn"'))
  assert.ok(!hostIdle.includes('id="coop-firewall-status"'))

  const hostFwBusy = renderCoop({
    launch: { ...baseLaunch, coopMode: 'host' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    firewall: { busy: true, result: null },
  })
  assert.match(hostFwBusy, /id="coop-firewall-btn"[^>]*disabled/)
  assert.ok(hostFwBusy.includes('Adding rule…'))

  const hostFwOk = renderCoop({
    launch: { ...baseLaunch, coopMode: 'host' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    firewall: {
      busy: false,
      result: { allowed: true, cancelled: false, ruleName: 'Absinth Co-op UDP 27060', port: 27060, error: null },
    },
  })
  assert.ok(hostFwOk.includes('class="coop-inline-badge is-ok" id="coop-firewall-status"'))
  assert.ok(hostFwOk.includes('Firewall rule ready (UDP 27060)'))

  const hostFwCancelled = renderCoop({
    launch: { ...baseLaunch, coopMode: 'host' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    firewall: {
      busy: false,
      result: { allowed: false, cancelled: true, ruleName: 'Absinth Co-op UDP 27060', port: 27060, error: 'canceled' },
    },
  })
  assert.ok(hostFwCancelled.includes('class="coop-inline-badge is-warn" id="coop-firewall-status"'))
  assert.ok(hostFwCancelled.includes('Firewall approval was canceled.'))

  // Stale port result is suppressed when the configured port changes.
  const hostFwStale = renderCoop({
    launch: { ...baseLaunch, coopMode: 'host', coopPort: 27061 },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    firewall: {
      busy: false,
      result: { allowed: true, cancelled: false, ruleName: 'Absinth Co-op UDP 27060', port: 27060, error: null },
    },
  })
  assert.ok(!hostFwStale.includes('id="coop-firewall-status"'))

  // 2. Join mode exposes Test Connection button + testing / reachable / timeout inline badges,
  //    and hides the Host Allow in Firewall button.
  const joinIdle = renderCoop({
    launch: { ...baseLaunch, coopMode: 'join' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
  })
  assert.ok(joinIdle.includes('id="coop-ping-btn"'))
  assert.ok(joinIdle.includes('data-action="coop-test-connection"'))
  assert.ok(joinIdle.includes('Test Connection'))
  assert.ok(!joinIdle.includes('id="coop-firewall-btn"'))

  const joinTesting = renderCoop({
    launch: { ...baseLaunch, coopMode: 'join' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    ping: { testing: true, target: '192.168.1.99:27060', result: null },
  })
  assert.match(joinTesting, /id="coop-ping-btn"[^>]*disabled/)
  assert.ok(joinTesting.includes('class="coop-inline-badge is-testing" id="coop-ping-status"'))
  assert.ok(joinTesting.includes('Testing 192.168.1.99:27060…'))

  const joinReachable = renderCoop({
    launch: { ...baseLaunch, coopMode: 'join' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    ping: {
      testing: false,
      target: '192.168.1.99:27060',
      result: { reachable: true, rttMs: 12, resolvedAddr: '192.168.1.99:27060', error: null, errorCode: null },
    },
  })
  assert.ok(joinReachable.includes('class="coop-inline-badge is-ok" id="coop-ping-status"'))
  assert.ok(joinReachable.includes('Host reachable · 12 ms'))

  const joinTimedOut = renderCoop({
    launch: { ...baseLaunch, coopMode: 'join' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    ping: {
      testing: false,
      target: '192.168.1.99:27060',
      result: { reachable: false, rttMs: null, resolvedAddr: '192.168.1.99:27060', error: 'timed out', errorCode: 'timeout' },
    },
  })
  assert.ok(joinTimedOut.includes('class="coop-inline-badge is-warn" id="coop-ping-status"'))
  assert.ok(joinTimedOut.includes('Host unreachable or timed out'))

  // 3. Play-tab Co-op banner renders nothing when off, and crisp purple banner with Configure + Turn off when active.
  assert.equal(renderCoopPlayBanner(baseLaunch, '192.168.1.42'), '')

  const playLoopback = renderCoopPlayBanner({ ...baseLaunch, coopMode: 'loopback' }, '192.168.1.42')
  assert.ok(playLoopback.includes('id="play-coop-banner"'))
  assert.ok(playLoopback.includes('Co-op active: Solo Loopback Test (UDP 27060)'))
  assert.ok(playLoopback.includes('data-action="coop-open-tab"'))
  assert.ok(playLoopback.includes('Configure'))
  assert.ok(playLoopback.includes('data-action="coop-turn-off"'))
  assert.ok(playLoopback.includes('Turn off'))

  const playHost = renderCoopPlayBanner({ ...baseLaunch, coopMode: 'host' }, '192.168.1.42')
  assert.ok(playHost.includes('Co-op active: Host Session (192.168.1.42:27060)'))
  assert.ok(playHost.includes('>HOST<'))

  const playHostNoIp = renderCoopPlayBanner({ ...baseLaunch, coopMode: 'host' }, null)
  assert.ok(playHostNoIp.includes('Co-op active: Host Session (UDP 27060)'))

  const playJoin = renderCoopPlayBanner({ ...baseLaunch, coopMode: 'join' }, '192.168.1.42')
  assert.ok(playJoin.includes('Co-op active: Join Session (192.168.1.99:27060)'))
  assert.ok(playJoin.includes('>JOIN<'))

  await setLanguage('de', null)
  const playDe = renderCoopPlayBanner({ ...baseLaunch, coopMode: 'loopback' }, '192.168.1.42')
  assert.ok(playDe.includes('Koop aktiv: Solo-Loopback-Test (UDP 27060)'))
  assert.ok(playDe.includes('Konfigurieren'))
  assert.ok(playDe.includes('Ausschalten'))
  const joinDeReachable = renderCoop({
    launch: { ...baseLaunch, coopMode: 'join' },
    localIp: '192.168.1.42',
    ready: true,
    busy: false,
    running: false,
    ping: {
      testing: false,
      target: '192.168.1.99:27060',
      result: { reachable: true, rttMs: 9, resolvedAddr: '192.168.1.99:27060', error: null, errorCode: null },
    },
  })
  assert.ok(joinDeReachable.includes('Host erreichbar · 9 ms'))
  assert.ok(joinDeReachable.includes('Verbindung testen'))
  await setLanguage('en', null)

  // 4. VM-sandboxed main.ts handlers invoke coop_ping_host, coop_add_firewall_rule, and turnOffCoopMode cleanly.
  const calls = []
  const addrInput = { value: '10.0.0.5' }
  const portInput = { value: '27065' }
  const vmState = {
    document: {
      querySelector(sel) {
        if (sel === '#coop-addr-input') return addrInput
        if (sel === '#coop-port-input') return portInput
        return null
      },
    },
    config: { launch: { ...baseLaunch, coopMode: 'join' } },
    tab: 'Coop',
    coopPingTesting: false,
    coopPingTarget: null,
    coopPingResult: null,
    coopPingRequest: 0,
    coopFirewallBusy: false,
    coopFirewallResult: null,
    updateInstalling: false,
    isBusyProcess: () => false,
    sanitizeCoopPort,
    t,
    saveConfig: async label => { calls.push(['saveConfig', label]) },
    renderPane() { calls.push('renderPane') },
    updateChrome() { calls.push('updateChrome') },
    async invoke(cmd, args) {
      calls.push([cmd, { ...args }])
      if (cmd === 'coop_ping_host') {
        return { reachable: true, rttMs: 14, resolvedAddr: `${args.addr}:${args.port}`, error: null, errorCode: null }
      }
      if (cmd === 'coop_add_firewall_rule') {
        return { allowed: true, cancelled: false, ruleName: `Absinth Co-op UDP ${args.port}`, port: args.port, error: null }
      }
      return null
    },
  }
  runInNewContext(
    compileMainFunctions(['runCoopPingTest', 'runCoopFirewallRule', 'turnOffCoopMode']),
    vmState,
  )

  await vmState.runCoopPingTest()
  assert.equal(vmState.config.launch.coopAddr, '10.0.0.5')
  assert.equal(vmState.config.launch.coopPort, 27065)
  assert.equal(vmState.coopPingTesting, false)
  assert.equal(vmState.coopPingResult.reachable, true)
  assert.equal(vmState.coopPingResult.rttMs, 14)
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'coop_ping_host' && c[1].addr === '10.0.0.5' && c[1].port === 27065))

  vmState.config.launch.coopMode = 'host'
  await vmState.runCoopFirewallRule()
  assert.equal(vmState.coopFirewallBusy, false)
  assert.equal(vmState.coopFirewallResult.allowed, true)
  assert.equal(vmState.coopFirewallResult.port, 27065)
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'coop_add_firewall_rule' && c[1].port === 27065))

  vmState.tab = 'Play'
  vmState.turnOffCoopMode()
  assert.equal(vmState.config.launch.coopMode, 'off')
  assert.equal(vmState.coopPingResult, null)
  assert.equal(vmState.coopFirewallResult, null)
})
