import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { graphicsTabFields, hdrSliderFields, icons, launchFields } from '../src/controls.ts'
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
      './crashAnalyzer',
      './mods',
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
const { esc, renderChoices, renderSwitch } = await import('../src/ui.ts')
const {
  photoMimeType,
  photoCacheKey,
  revokeStalePhotoUrls,
  clearAllPhotoUrls,
  copyPhotoToClipboard,
  filterPhotos,
  getPhotoDistricts,
  renderPhotos,
} = await import('../src/photos.ts')
const { formatSessionTags, renderSessionHistoryCard } = await import('../src/sessionHistory.ts')
const { quickActionLabel, renderCrashAnalyzerCard } = await import('../src/crashAnalyzer.ts')
const { modProfileDisplayName, renderMods } = await import('../src/mods.ts')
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
      if (selector === '#gfx-profile-name-input' || selector === '#gfx-rename-input' || selector === '#mod-profile-name-input') {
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
    photoBatchBusy: false,
    photoConfirmDelete: 'photo_20261213_210500.jpg',
    photoConfirmBatchDelete: false,
    photoLightboxFile: 'photo_20261213_210500.jpg',
    photoFilter: 'all',
    photoDistrictFilter: '',
    photoSelectMode: false,
    photoSelected: new Set(),
    photoCache: new Map(),
    photoLoadGeneration: 0,
    filterPhotos,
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
  for (const file of [
    '../src/photos.ts',
    '../src/coop.ts',
    '../src/sessionHistory.ts',
    '../src/crashAnalyzer.ts',
    '../src/mods.ts',
    '../src/graphicsProfiles.ts',
    '../src/achievements.ts',
  ]) {
    assert.doesNotMatch(read(file), /\bVODKA\b/, file)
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

test('Photo Gallery v2 renders favorites, district tags/filter, multi-select bar, and wires favorite/ZIP/batch-delete IPC', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const photos = [
    {
      fileName: 'photo_001.jpg',
      sizeBytes: 1_500_000,
      width: 3440,
      height: 1440,
      modifiedAt: 1_765_660_000,
      createdAt: 1_765_660_000,
      district: 'Vice Beach',
      favorite: true,
    },
    {
      fileName: 'photo_002.jpg',
      sizeBytes: 900_000,
      width: 1920,
      height: 1080,
      modifiedAt: 1_765_650_000,
      createdAt: 1_765_650_000,
      district: 'Downtown',
      favorite: false,
    },
    {
      fileName: 'photo_003.png',
      sizeBytes: 800_000,
      width: 1920,
      height: 1080,
      modifiedAt: 1_765_640_000,
      createdAt: 1_765_640_000,
      district: null,
      favorite: false,
    },
  ]

  // Helper checks
  assert.deepEqual(getPhotoDistricts(photos), ['Downtown', 'Vice Beach'])
  assert.deepEqual(filterPhotos(photos, 'favorites', '').map(p => p.fileName), ['photo_001.jpg'])
  assert.deepEqual(filterPhotos(photos, 'all', 'Downtown').map(p => p.fileName), ['photo_002.jpg'])
  assert.deepEqual(filterPhotos(photos, 'favorites', 'Downtown'), [])

  // District selector is hidden when no photo has a district tag.
  const noDistrictHtml = renderPhotos({
    payload: { folder: 'X:\\Photos', photos: [photos[2]] },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    lightboxFile: null,
    urls: new Map(),
    photoExportEnabled: true,
  })
  assert.ok(!noDistrictHtml.includes('id="photos-district-filter"'))
  assert.ok(noDistrictHtml.includes('id="photos-select-toggle"'))
  assert.ok(noDistrictHtml.includes('data-photo-filter="favorites"'))

  // Full v2 view: filter counts, district select, district chip, favorite active state, lightbox favorite & district chip.
  const fullHtml = renderPhotos({
    payload: { folder: 'X:\\Photos', photos },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    lightboxFile: 'photo_001.jpg',
    urls: new Map(),
    photoExportEnabled: true,
    filter: 'all',
    districtFilter: '',
  })
  assert.ok(fullHtml.includes('id="photos-district-filter"'))
  assert.ok(fullHtml.includes('<option value="Vice Beach">Vice Beach</option>'))
  assert.ok(fullHtml.includes('<option value="Downtown">Downtown</option>'))
  assert.ok(fullHtml.includes('class="photo-district-chip"'))
  assert.match(fullHtml, /class="photo-fav-btn is-favorite"[^>]*data-photo-favorite="photo_001\.jpg"[^>]*aria-pressed="true"/)
  assert.match(fullHtml, /class="btn sm photo-lightbox-fav is-favorite"[^>]*data-photo-favorite="photo_001\.jpg"/)

  // Filtered empty state shows clear-filters CTA.
  const filteredEmpty = renderPhotos({
    payload: { folder: 'X:\\Photos', photos },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    lightboxFile: null,
    urls: new Map(),
    photoExportEnabled: true,
    filter: 'favorites',
    districtFilter: 'Downtown',
  })
  assert.ok(filteredEmpty.includes('No photos match the current filter.'))
  assert.ok(filteredEmpty.includes('data-action="photos-clear-filters"'))

  // Multi-select mode renders checkboxes, selection bar, Export ZIP ({0}), and two-step batch delete.
  const selectHtml = renderPhotos({
    payload: { folder: 'X:\\Photos', photos },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    confirmBatchDelete: false,
    lightboxFile: null,
    urls: new Map(),
    photoExportEnabled: true,
    selectMode: true,
    selected: new Set(['photo_001.jpg', 'photo_002.jpg']),
  })
  assert.ok(selectHtml.includes('id="photos-selection-bar"'))
  assert.ok(selectHtml.includes('2 selected'))
  assert.ok(selectHtml.includes('data-photo-select-check="photo_001.jpg"'))
  assert.ok(selectHtml.includes('data-action="photos-select-all"'))
  assert.ok(selectHtml.includes('data-action="photos-select-clear"'))
  assert.ok(selectHtml.includes('Export ZIP (2)'))
  assert.ok(selectHtml.includes('Delete (2)'))

  const confirmBatchHtml = renderPhotos({
    payload: { folder: 'X:\\Photos', photos },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    confirmBatchDelete: true,
    lightboxFile: null,
    urls: new Map(),
    photoExportEnabled: true,
    selectMode: true,
    selected: new Set(['photo_001.jpg', 'photo_002.jpg']),
  })
  assert.ok(confirmBatchHtml.includes('id="photos-batch-delete-confirm"'))
  assert.ok(confirmBatchHtml.includes('Confirm delete (2)'))
  assert.ok(confirmBatchHtml.includes('id="photos-batch-delete-cancel"'))

  // German translations render cleanly for Photo Gallery v2.
  await setLanguage('de', null)
  const deHtml = renderPhotos({
    payload: { folder: 'X:\\Photos', photos },
    loading: false,
    busyFile: null,
    confirmDelete: null,
    lightboxFile: null,
    urls: new Map(),
    photoExportEnabled: true,
    selectMode: true,
    selected: new Set(['photo_001.jpg']),
  })
  assert.ok(deHtml.includes('Favoriten'))
  assert.ok(deHtml.includes('Alle Bezirke'))
  assert.ok(deHtml.includes('ZIP exportieren (1)'))
  await setLanguage('en', null)

  // VM-sandboxed main.ts handlers: togglePhotoFavorite, exportSelectedPhotosZip, deleteSelectedPhotos.
  const calls = []
  const notices = []
  const vmState = {
    config: { paths: { dataDir: 'X:\\Isolated' } },
    tab: 'Photos',
    photosPayload: { folder: 'X:\\Isolated\\7952987A\\Photos', photos: photos.map(p => ({ ...p })) },
    photoBusyFile: null,
    photoBatchBusy: false,
    photoConfirmDelete: null,
    photoConfirmBatchDelete: true,
    photoLightboxFile: 'photo_002.jpg',
    photoFilter: 'all',
    photoDistrictFilter: 'Downtown',
    photoSelectMode: true,
    photoSelected: new Set(['photo_001.jpg', 'photo_002.jpg']),
    photoCache: new Map(),
    photoLoadGeneration: 0,
    revokeStalePhotoUrls,
    getPhotoDistricts,
    loadMissingPhotoBlobs: async () => {},
    renderPane() { calls.push('renderPane') },
    el: id => (id === 'topbar-meta' ? { textContent: '' } : null),
    getTopbarSubtitle: () => '1 photo',
    t,
    setNotice: (msg, err = false) => notices.push([msg, err]),
    save: async opts => {
      calls.push(['dialog_save', opts.defaultPath, [...opts.filters[0].extensions]])
      return 'X:\\Exports\\absinth-photos.zip'
    },
    async invoke(cmd, args) {
      calls.push([cmd, args ? { ...args } : undefined])
      if (cmd === 'toggle_photo_favorite') {
        const nextPhotos = vmState.photosPayload.photos.map(p =>
          p.fileName === args.fileName ? { ...p, favorite: !p.favorite } : p,
        )
        return { folder: vmState.photosPayload.folder, photos: nextPhotos }
      }
      if (cmd === 'export_photos_zip') {
        return args.fileNames.length
      }
      if (cmd === 'delete_photos') {
        return {
          folder: vmState.photosPayload.folder,
          photos: vmState.photosPayload.photos.filter(p => !args.fileNames.includes(p.fileName)),
        }
      }
      return null
    },
  }
  runInNewContext(
    compileMainFunctions(['togglePhotoFavorite', 'exportSelectedPhotosZip', 'deleteSelectedPhotos']),
    vmState,
  )

  await vmState.togglePhotoFavorite('photo_002.jpg')
  assert.equal(vmState.photosPayload.photos.find(p => p.fileName === 'photo_002.jpg').favorite, true)
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'toggle_photo_favorite' && c[1].fileName === 'photo_002.jpg'))

  await vmState.exportSelectedPhotosZip()
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'dialog_save' && c[1] === 'absinth-photos.zip'))
  assert.ok(
    calls.some(
      c =>
        Array.isArray(c) &&
        c[0] === 'export_photos_zip' &&
        c[1].destination === 'X:\\Exports\\absinth-photos.zip' &&
        c[1].fileNames.length === 2,
    ),
  )
  assert.deepEqual(notices.at(-1), ['Exported 2 photos to X:\\Exports\\absinth-photos.zip.', false])

  await vmState.deleteSelectedPhotos()
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'delete_photos' && c[1].fileNames.length === 2))
  assert.equal(vmState.photosPayload.photos.length, 1)
  assert.equal(vmState.photoSelected.size, 0)
  assert.equal(vmState.photoConfirmBatchDelete, false)
  assert.equal(vmState.photoLightboxFile, null)
  assert.equal(vmState.photoDistrictFilter, '')
  assert.deepEqual(notices.at(-1), ['Deleted 2 photos.', false])
})

test('Settings & Keybinds Backup renders controls and wires portable export + .bak restore confirmation flow', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const calls = []
  const notices = []
  const dialogs = []
  const restoredConfig = {
    paths: { dataDir: 'X:\\Isolated\\Data' },
    launch: { console: 'series-x', perfOverlayLoc: 'coords' },
    theme: { preset: 'obsidian', colors: { accent: '#9d4edd' } },
    language: 'de',
    window: { maximized: false },
  }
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
    boot: { systemLanguage: 'en-US' },
    config: {
      paths: { dataDir: 'X:\\Isolated\\Data' },
      launch: { console: 'series-s', perfOverlayLoc: 'off' },
      theme: { preset: 'ember', colors: {} },
      language: 'en',
      window: { maximized: false },
    },
    tab: 'Settings',
    settingsTab: 'game',
    configBackupBusy: false,
    updateInstalling: false,
    bindingsRevision: 0,
    bindingsState: { sensitivity: 0.135 },
    bindingsSource: { path: 'X:\\bindings.ini', digest: 'abc' },
    bindingsLoading: false,
    capturingBind: null,
    paletteOpen: true,
    icons,
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    isBusyProcess: () => false,
    flushPendingWrites: async () => { calls.push('flushPendingWrites') },
    applyThemeToDocument: theme => { calls.push(['applyThemeToDocument', theme.preset]) },
    setLanguage: async (lang, sys) => { calls.push(['setLanguage', lang, sys]); return lang },
    mountShell: () => { calls.push('mountShell') },
    renderPane: () => { calls.push('renderPane') },
    drawSettingsTabContent: () => { calls.push('drawSettingsTabContent') },
    updateChrome: () => { calls.push('updateChrome') },
    updateSetupBadge: () => { calls.push('updateSetupBadge') },
    syncWindowMaxState: async () => { calls.push('syncWindowMaxState') },
    refreshSettings: async () => { calls.push('refreshSettings') },
    refreshBindings: async () => { calls.push('refreshBindings') },
    refreshReady: async () => { calls.push('refreshReady') },
    setNotice: (msg, err = false) => notices.push([msg, err]),
    save: async opts => {
      calls.push(['dialog_save', opts.defaultPath])
      return 'X:\\Backups\\absinth-settings-backup.json'
    },
    open: async opts => {
      calls.push(['dialog_open', [...opts.filters[0].extensions]])
      return 'X:\\Backups\\absinth-settings-backup.json'
    },
    async invoke(cmd, args) {
      calls.push([cmd, args ? { ...args } : undefined])
      if (cmd === 'export_config_bundle') {
        return {
          destination: args.destination,
          includedPaths: args.includePaths,
          includedSettingsIni: true,
          includedBindingsIni: true,
        }
      }
      if (cmd === 'import_config_bundle') {
        return {
          config: restoredConfig,
          restoredConfig: true,
          restoredSettingsIni: true,
          restoredBindingsIni: true,
          restoredCount: 3,
          backupsCreated: 3,
        }
      }
      return null
    },
  }
  runInNewContext(
    compileMainFunctions(['renderConfigBackupSection', 'exportConfigBackup', 'importConfigBackup']),
    vmState,
  )

  const sectionHtml = vmState.renderConfigBackupSection()
  assert.ok(sectionHtml.includes('id="config-backup-section"'))
  assert.ok(sectionHtml.includes('Settings &amp; Keybinds Backup'))
  assert.ok(sectionHtml.includes('id="config-backup-export"'))
  assert.ok(sectionHtml.includes('data-action="config-backup-export"'))
  assert.ok(sectionHtml.includes('id="config-backup-import"'))
  assert.ok(sectionHtml.includes('data-action="config-backup-import"'))
  assert.ok(sectionHtml.includes('.bak'))

  await vmState.exportConfigBackup()
  assert.ok(calls.includes('flushPendingWrites'))
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'dialog_save' && c[1] === 'absinth-settings-backup.json'))
  assert.ok(
    calls.some(
      c =>
        Array.isArray(c) &&
        c[0] === 'export_config_bundle' &&
        c[1].includePaths === false &&
        c[1].destination === 'X:\\Backups\\absinth-settings-backup.json',
    ),
  )
  assert.deepEqual(notices.at(-1), ['Exported settings backup to X:\\Backups\\absinth-settings-backup.json.', false])

  calls.length = 0
  await vmState.importConfigBackup()
  assert.equal(dialogs.length, 1)
  assert.ok(dialogs[0].innerHTML.includes('.bak'))
  assert.ok(dialogs[0].innerHTML.includes('launcher-config.json'))
  assert.ok(dialogs[0].innerHTML.includes('settings.ini'))
  assert.ok(dialogs[0].innerHTML.includes('bindings.ini'))

  await dialogs[0].querySelector('[data-dialog-submit]').onclick()
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'import_config_bundle'))
  assert.equal(vmState.config.language, 'de')
  assert.equal(vmState.config.launch.perfOverlayLoc, 'coords')
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'applyThemeToDocument' && c[1] === 'obsidian'))
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'setLanguage' && c[1] === 'de'))
  assert.ok(calls.includes('mountShell'))
  assert.ok(calls.includes('refreshSettings'))
  assert.ok(calls.includes('refreshBindings'))
  assert.ok(calls.includes('refreshReady'))
  assert.equal(vmState.paletteOpen, false)
  assert.deepEqual(notices.at(-1), ['Restored settings backup (3 files updated).', false])
})

test('F9 Overlay Location selector is grouped beside Position & Opacity and localized across all 12 locales', async () => {
  globalThis.document = { documentElement: {} }
  const locField = launchFields.find(f => f.key === 'perfOverlayLoc')
  assert.ok(locField)
  assert.equal(locField.control, 'select')
  assert.deepEqual(locField.choices, [
    ['off', 'Off'],
    ['district', 'District'],
    ['coords', 'District + Coords'],
  ])
  assert.equal(graphicsTabFields.filter(k => k === 'perfOverlayLoc').length, 1)
  assert.equal(graphicsTabFields[graphicsTabFields.indexOf('perfOverlayOpacity') + 1], 'perfOverlayLoc')

  const config = { launch: { perfOverlayLoc: 'off' } }
  const vmState = {
    config,
    boot: { defaultLaunch: { perfOverlayLoc: 'off' } },
    launchFields,
    hdrSliderFields,
    getLanguage,
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    icons: {},
    HTMLInputElement: class {},
    isNvidiaGpu: () => false,
    settingValue: () => 'default',
    setLaunchOptionValue(key, value) { config.launch[key] = value },
  }
  runInNewContext(
    compileMainFunctions(['renderLaunchFieldRow', 'getFieldDimState', 'isLaunchModified', 'handleLaunchInput', 'launchChoiceLabel']),
    vmState,
  )

  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    if (code !== 'en') {
      assert.notEqual(t(locField.label), locField.label, code)
      assert.notEqual(t(locField.description), locField.description, code)
    }
    for (const [value, label] of locField.choices) {
      vmState.handleLaunchInput({ value, reportValidity: () => true }, 'perfOverlayLoc')
      const html = vmState.renderLaunchFieldRow(locField)
      assert.match(html, /<select [^>]*data-option="perfOverlayLoc">/)
      assert.ok(html.includes(`<option value="${value}" selected>${esc(t(label))}</option>`), code)
      assert.equal(config.launch.perfOverlayLoc, value)
    }
  }
  await setLanguage('en', null)
})

test('Session History v2 renders SVG timeline and legacy trend fallback plus CSV/JSON export IPC', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const baseSettings = {
    console: 'series-s',
    resolution: '1920x1080',
    ultrawide: false,
    upscaler: 'dlss',
    upscalerMode: 'quality',
    frameGeneration: 'default',
    displaySync: 'vrr',
    textureDetail: 'full',
    profileName: null,
  }

  const withTimeline = {
    id: 'sess-timeline',
    pid: 2001,
    startedAt: 1_765_700_000,
    endedAt: 1_765_700_600,
    durationSecs: 600,
    frames: 36_000,
    avgFps: 60.0,
    avgFrameMs: 16.7,
    low1Fps: 48.0,
    low01Fps: 40.0,
    p95Ms: 20.0,
    p95Fps: 50.0,
    p99Ms: 24.0,
    p99Fps: 41.7,
    hitchCount: 1,
    vramPeakMb: 6420,
    settings: baseSettings,
    timeline: [
      { tSec: 5, fps: 58.2, frameMs: 17.2, vramMb: 5900 },
      { tSec: 10, fps: 61.4, frameMs: 16.3, vramMb: 6200 },
      { tSec: 15, fps: 63.0, frameMs: 15.9, vramMb: 6420 },
    ],
  }

  // 1. Timeline SVG renders curve + min/avg/max across fps, frameMs, and vramMb.
  for (const [metric, unitMarker] of [
    ['fps', '63.0 FPS'],
    ['frameMs', '15.9 ms'],
    ['vramMb', '6420 MB'],
  ]) {
    const html = renderSessionHistoryCard({
      records: [withTimeline],
      compareOpen: false,
      baseId: null,
      targetId: null,
      confirmClear: false,
      busy: false,
      chartMetric: metric,
    })
    assert.ok(html.includes('id="session-graph-panel"'), metric)
    assert.ok(html.includes('data-chart-mode="timeline"'), metric)
    assert.ok(html.includes(`data-active-metric="${metric}"`), metric)
    assert.ok(html.includes('<svg class="sh-graph-svg"'), metric)
    assert.ok(html.includes('<polyline class="sh-graph-line"'), metric)
    assert.ok(html.includes(unitMarker), metric)
    assert.ok(html.includes('id="session-export-csv"'), metric)
    assert.ok(html.includes('data-action="session-export-csv"'), metric)
    assert.ok(html.includes('id="session-export-json"'), metric)
    assert.ok(html.includes('data-action="session-export-json"'), metric)
  }

  // 2. Legacy sessions without timeline fall back cleanly to multi-session trend or single-session marker.
  const legacyOld = { ...withTimeline, id: 'legacy-1', avgFps: 52.0, timeline: undefined }
  const legacyNew = { ...withTimeline, id: 'legacy-2', avgFps: 66.5, timeline: [] }
  const trendHtml = renderSessionHistoryCard({
    records: [legacyNew, legacyOld],
    compareOpen: false,
    baseId: legacyOld.id,
    targetId: legacyNew.id,
    confirmClear: false,
    busy: false,
    chartMetric: 'fps',
  })
  assert.ok(trendHtml.includes('data-chart-mode="trend"'))
  assert.ok(trendHtml.includes('Recent sessions trend'))
  assert.ok(trendHtml.includes('<polyline class="sh-graph-line"'))

  const singleHtml = renderSessionHistoryCard({
    records: [legacyNew],
    compareOpen: false,
    baseId: null,
    targetId: null,
    confirmClear: false,
    busy: false,
    chartMetric: 'fps',
  })
  assert.ok(singleHtml.includes('data-chart-mode="single"'))
  assert.ok(singleHtml.includes('Timeline sampling starts on your next session.'))

  // 3. VM-sandboxed exportSessionHistory wires save dialog + session_history_export for CSV and JSON.
  const calls = []
  const notices = []
  const vmState = {
    config: { paths: { dataDir: 'X:\\Isolated' } },
    tab: 'Play',
    sessionHistory: [withTimeline, legacyOld],
    sessionHistoryBusy: false,
    updateInstalling: false,
    updateSessionHistoryCard() { calls.push('updateCard') },
    t,
    setNotice(msg, err = false) { notices.push([msg, err]) },
    save: async opts => {
      calls.push(['dialog_save', opts.defaultPath, [...opts.filters[0].extensions]])
      return `X:\\Exports\\${opts.defaultPath}`
    },
    async invoke(cmd, args) {
      calls.push([cmd, { ...args }])
      return 2
    },
  }
  runInNewContext(compileMainFunctions(['exportSessionHistory']), vmState)

  await vmState.exportSessionHistory('csv')
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'dialog_save' && c[1] === 'absinth-sessions.csv'))
  assert.ok(
    calls.some(
      c =>
        Array.isArray(c) &&
        c[0] === 'session_history_export' &&
        c[1].format === 'csv' &&
        c[1].destination === 'X:\\Exports\\absinth-sessions.csv',
    ),
  )
  assert.deepEqual(notices.at(-1), ['Exported 2 sessions to X:\\Exports\\absinth-sessions.csv.', false])

  await vmState.exportSessionHistory('json')
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'dialog_save' && c[1] === 'absinth-sessions.json'))
  assert.ok(
    calls.some(
      c =>
        Array.isArray(c) &&
        c[0] === 'session_history_export' &&
        c[1].format === 'json' &&
        c[1].destination === 'X:\\Exports\\absinth-sessions.json',
    ),
  )
})

test('Crash Analyzer renders idle, error/warn/ok states, quick actions, and wires analyze & support bundle IPC', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const idleHtml = renderCrashAnalyzerCard({
    analysis: null,
    analyzing: false,
    exporting: false,
    error: null,
    lastBundle: null,
  })
  assert.ok(idleHtml.includes('id="crash-analyzer-card"'))
  assert.ok(idleHtml.includes('id="crash-analyze-btn"'))
  assert.ok(idleHtml.includes('data-action="crash-analyze"'))
  assert.ok(idleHtml.includes('id="crash-export-bundle-btn"'))
  assert.ok(idleHtml.includes('data-action="crash-export-bundle"'))
  assert.ok(!idleHtml.includes('id="crash-severity-badge"'))

  const errorHtml = renderCrashAnalyzerCard({
    analysis: {
      severity: 'error',
      code: 'd3d12_device_removed',
      title: 'GPU device removed or VRAM exhausted (D3D12)',
      summary: 'The Direct3D 12 graphics device reset, hung, or ran out of video memory.',
      evidence: ['[stderr] larp: host gpu failure: DXGI_ERROR_DEVICE_HUNG (0x887A0006)'],
      recommendations: ['Use Series S or lower Texture Detail.'],
      quickAction: 'notice-open-graphics',
      logPath: 'C:\\Users\\<redacted>\\AppData\\Roaming\\app.skuza.vodka\\logs\\launcher.log',
    },
    analyzing: false,
    exporting: false,
    error: null,
    lastBundle: {
      destination: 'X:\\Support\\absinth-support-bundle.zip',
      sizeBytes: 49_152,
      includedFiles: ['launcher.log', 'settings.ini', 'diagnosis.json'],
      diagnosisCode: 'd3d12_device_removed',
    },
  })
  assert.ok(errorHtml.includes('data-severity="error"'))
  assert.ok(errorHtml.includes('Crash detected'))
  assert.ok(errorHtml.includes('id="crash-evidence"'))
  assert.ok(errorHtml.includes('0x887A0006'))
  assert.ok(errorHtml.includes('id="crash-recommendations"'))
  assert.ok(errorHtml.includes('id="crash-quick-action-btn"'))
  assert.ok(errorHtml.includes('data-action="notice-open-graphics"'))
  assert.ok(errorHtml.includes('id="crash-bundle-note"'))
  assert.ok(errorHtml.includes('Support bundle saved (3 files)'))

  assert.equal(quickActionLabel('open-mods'), 'Open Mods')
  assert.equal(quickActionLabel('notice-open-setup'), 'Open PC Setup')

  // German translation check for Crash Analyzer labels & diagnosis titles.
  await setLanguage('de', null)
  const deHtml = renderCrashAnalyzerCard({
    analysis: {
      severity: 'ok',
      code: 'healthy',
      title: 'No crash detected',
      summary: 'Healthy.',
      evidence: [],
      recommendations: [],
      quickAction: null,
      logPath: null,
    },
    analyzing: false,
    exporting: false,
    error: null,
    lastBundle: null,
  })
  assert.ok(deHtml.includes('Absturz-Analyse'))
  assert.ok(deHtml.includes('In Ordnung'))
  assert.ok(deHtml.includes('Kein Absturz erkannt'))
  await setLanguage('en', null)

  // VM-sandboxed runCrashAnalysis & exportSupportBundle.
  const calls = []
  const notices = []
  const vmState = {
    config: { paths: { dataDir: 'X:\\Isolated' } },
    crashAnalysis: null,
    crashAnalyzing: false,
    crashExporting: false,
    crashAnalyzerError: null,
    crashLastBundle: null,
    updateInstalling: false,
    updateCrashAnalyzerCard() { calls.push('updateCard') },
    flushPendingWrites: async () => { calls.push('flushPendingWrites') },
    t,
    setNotice(msg, err = false) { notices.push([msg, err]) },
    save: async opts => {
      calls.push(['dialog_save', opts.defaultPath])
      return 'X:\\Support\\absinth-support-bundle.zip'
    },
    async invoke(cmd, args) {
      calls.push([cmd, { ...args }])
      if (cmd === 'analyze_last_crash') {
        return {
          severity: 'ok',
          code: 'healthy',
          title: 'No crash detected',
          summary: 'Clean.',
          evidence: [],
          recommendations: [],
          quickAction: null,
          logPath: null,
        }
      }
      if (cmd === 'export_support_bundle') {
        return {
          destination: args.destination,
          sizeBytes: 8192,
          includedFiles: ['launcher.log', 'diagnosis.json'],
          diagnosisCode: 'healthy',
        }
      }
      return null
    },
  }
  runInNewContext(compileMainFunctions(['runCrashAnalysis', 'exportSupportBundle']), vmState)

  await vmState.runCrashAnalysis()
  assert.equal(vmState.crashAnalyzing, false)
  assert.equal(vmState.crashAnalysis.code, 'healthy')
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'analyze_last_crash'))

  await vmState.exportSupportBundle()
  assert.equal(vmState.crashExporting, false)
  assert.ok(calls.includes('flushPendingWrites'))
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'export_support_bundle'))
  assert.equal(vmState.crashLastBundle.includedFiles.length, 2)
  assert.deepEqual(notices.at(-1), ['Support bundle saved to X:\\Support\\absinth-support-bundle.zip.', false])
})

test('Mod Manager v2 renders dropzone, conflict banner, and Vanilla/Co-op Safe/custom Mod Profiles + IPC flows', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const profiles = [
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
    {
      id: 'custom-gfx',
      name: 'Graphics Loadout',
      builtin: false,
      disableNativeMods: false,
      viseEnabled: true,
      disabledMods: [],
      disabledVisePlugins: [],
      disabledViseScripts: [],
    },
  ]

  const modList = {
    folders: [{ path: 'X:\\Absinth\\mods', exists: true, default: true, fromEnv: false }],
    mods: [],
    noMods: false,
    warnings: [],
    conflicts: [
      {
        fileName: 'reshade.asi',
        kind: 'native',
        locations: ['X:\\Absinth\\mods\\reshade.asi', 'X:\\Extra\\reshade.asi'],
      },
    ],
    vise: null,
  }

  const html = renderMods(modList, '', false, false, {
    profiles,
    activeProfileId: 'coop-safe',
    dragOver: true,
    installing: false,
  })
  assert.ok(html.includes('id="mods-dropzone"'))
  assert.ok(html.includes('mod-dropzone is-drag-over'))
  assert.ok(html.includes('id="mods-install"'))
  assert.ok(html.includes('data-action="mods-install"'))
  assert.ok(html.includes('id="mod-profiles-bar"'))
  assert.ok(html.includes('data-mod-profile-apply="vanilla"'))
  assert.ok(html.includes('data-mod-profile-apply="coop-safe"'))
  assert.match(html, /data-mod-profile-apply="coop-safe"[^>]*aria-pressed="true"/)
  assert.ok(html.includes('data-mod-profile-apply="custom-gfx"'))
  assert.ok(html.includes('data-mod-profile-delete="custom-gfx"'))
  assert.ok(!html.includes('data-mod-profile-delete="vanilla"'))
  assert.ok(!html.includes('data-mod-profile-delete="coop-safe"'))
  assert.ok(html.includes('id="mods-profile-save"'))
  assert.ok(html.includes('id="mods-conflicts"'))
  assert.ok(html.includes('Mod conflicts detected (1)'))
  assert.ok(html.includes('reshade.asi'))

  // German localized profile names & dropzone strings.
  await setLanguage('de', null)
  assert.equal(modProfileDisplayName(profiles[1]), 'Koop-sicher')
  const deHtml = renderMods(modList, '', false, false, { profiles, activeProfileId: 'vanilla' })
  assert.ok(deHtml.includes('Mod-Profile'))
  assert.ok(deHtml.includes('Koop-sicher'))
  assert.ok(deHtml.includes('Mod-Konflikte erkannt (1)'))
  await setLanguage('en', null)

  // VM-sandboxed installModFilesFromPaths, applyModProfile, save & delete dialogs.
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
    config: { paths: { modsDir: '' }, launch: { disableNativeMods: false } },
    tab: 'Mods',
    modsBusy: false,
    modsInstalling: false,
    modsDragOver: false,
    modsRequest: 0,
    modProfiles: [...profiles],
    activeModProfileId: null,
    modsLocked: () => false,
    setModsDragOver(next) { vmState.modsDragOver = next },
    renderPane() { calls.push('renderPane') },
    refreshMods: async () => { calls.push('refreshMods') },
    changeMods: async fn => { await fn() },
    modProfileDisplayName,
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    setNotice(msg, err = false) { notices.push([msg, err]) },
    async invoke(cmd, args) {
      calls.push([cmd, args ? { ...args } : undefined])
      if (cmd === 'install_mod_files') {
        return { installed: ['camera.asi'], overwritten: [], skipped: ['readme.txt'], targetDir: 'X:\\Absinth\\mods' }
      }
      if (cmd === 'apply_mod_profile') {
        return { profileName: 'Co-op Safe', disableNativeMods: true, changedCount: 2 }
      }
      if (cmd === 'save_mod_profile') {
        return [...vmState.modProfiles, { ...profiles[2], id: 'custom-new', name: args.name }]
      }
      if (cmd === 'delete_mod_profile') {
        return vmState.modProfiles.filter(p => p.id !== args.id)
      }
      return null
    },
  }
  runInNewContext(
    compileMainFunctions([
      'installModFilesFromPaths',
      'applyModProfile',
      'showSaveModProfileDialog',
      'showDeleteModProfileDialog',
    ]),
    vmState,
  )

  await vmState.installModFilesFromPaths(['X:\\Downloads\\camera.asi'])
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'install_mod_files'))
  assert.deepEqual(notices.at(-1), ['Installed 1 mod file(s) (1 skipped).', false])

  await vmState.applyModProfile('coop-safe')
  assert.equal(vmState.config.launch.disableNativeMods, true)
  assert.equal(vmState.activeModProfileId, 'coop-safe')
  assert.deepEqual(notices.at(-1), ['Applied mod profile “Co-op Safe”.', false])

  vmState.showSaveModProfileDialog()
  const saveDialog = dialogs.at(-1)
  const saveInput = saveDialog.querySelector('#mod-profile-name-input')
  saveInput.value = 'Photo Mods'
  saveInput.oninput()
  await saveDialog.querySelector('[data-dialog-submit]').onclick()
  assert.ok(vmState.modProfiles.some(p => p.name === 'Photo Mods'))
  assert.equal(vmState.activeModProfileId, 'custom-new')

  const created = vmState.modProfiles.find(p => p.id === 'custom-new')
  vmState.showDeleteModProfileDialog(created)
  await dialogs.at(-1).querySelector('[data-dialog-submit]').onclick()
  assert.equal(vmState.modProfiles.some(p => p.id === 'custom-new'), false)
  assert.equal(vmState.activeModProfileId, null)
})

test('Auto-Save Backups toggle, list UI, restore confirmation dialog, and delete IPC work across locales', async () => {
  globalThis.document = { documentElement: {} }
  const backupField = launchFields.find(f => f.key === 'autoSaveBackup')
  assert.ok(backupField)
  assert.equal(backupField.control, 'toggle')
  assert.equal(backupField.label, 'Auto-Save Backups')

  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    if (code !== 'en') {
      assert.notEqual(t(backupField.label), backupField.label, code)
      assert.notEqual(t(backupField.description), backupField.description, code)
    }
  }
  await setLanguage('en', null)

  const sampleBackup = {
    fileName: 'autosave-1765700000.zip',
    createdAt: 1_765_700_000,
    sizeBytes: 65_536,
    fileCount: 4,
  }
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
    config: { paths: { dataDir: 'X:\\Isolated' }, launch: { autoSaveBackup: true, autoSaveBackupKeep: 5 } },
    tab: 'Settings',
    settingsTab: 'game',
    autoSaveBackups: [sampleBackup],
    autoSaveBackupsLoading: false,
    autoSaveBackupsBusy: false,
    autoSaveBackupsRequest: 0,
    updateInstalling: false,
    isBusyProcess: () => false,
    renderFieldByKey: key => `<div data-field="${key}"></div>`,
    formatBytes: bytes => `${Math.round(bytes / 1024)} KiB`,
    drawSettingsTabContent() { calls.push('drawSettings') },
    refreshAutoSaveBackups: async () => { calls.push('refreshAutoSaveBackups') },
    refreshSaveProfiles: async () => { calls.push('refreshSaveProfiles') },
    refreshSettings: async () => { calls.push('refreshSettings') },
    refreshAchievements: async () => { calls.push('refreshAchievements') },
    getLanguage,
    icons,
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    setNotice(msg, err = false) { notices.push([msg, err]) },
    async invoke(cmd, args) {
      calls.push([cmd, { ...args }])
      if (cmd === 'create_auto_save_backup_now') return sampleBackup
      if (cmd === 'restore_auto_save_backup') return 4
      return null
    },
  }
  runInNewContext(
    compileMainFunctions([
      'renderAutoSaveBackupsSection',
      'createAutoSaveBackupNow',
      'showRestoreAutoSaveBackupDialog',
      'deleteAutoSaveBackup',
    ]),
    vmState,
  )

  const html = vmState.renderAutoSaveBackupsSection()
  assert.ok(html.includes('id="auto-save-backups-section"'))
  assert.ok(html.includes('data-field="autoSaveBackup"'))
  assert.ok(html.includes('id="auto-backup-create-now"'))
  assert.ok(html.includes('autosave-1765700000.zip'))
  assert.ok(html.includes('data-action="auto-backup-restore"'))
  assert.ok(html.includes('data-action="auto-backup-delete"'))

  await vmState.createAutoSaveBackupNow()
  assert.ok(calls.some(c => Array.isArray(c) && c[0] === 'create_auto_save_backup_now'))
  assert.deepEqual(notices.at(-1), ['Created auto-save backup “autosave-1765700000.zip”.', false])

  vmState.showRestoreAutoSaveBackupDialog(sampleBackup)
  assert.equal(dialogs.length, 1)
  assert.ok(dialogs[0].innerHTML.includes('autosave-1765700000.zip'))
  await dialogs[0].querySelector('[data-dialog-submit]').onclick()
  assert.ok(
    calls.some(
      c =>
        Array.isArray(c) &&
        c[0] === 'restore_auto_save_backup' &&
        c[1].fileName === 'autosave-1765700000.zip',
    ),
  )
  assert.deepEqual(notices.at(-1), ['Restored 4 save files from “autosave-1765700000.zip”.', false])

  await vmState.deleteAutoSaveBackup(sampleBackup.fileName)
  assert.ok(
    calls.some(
      c =>
        Array.isArray(c) &&
        c[0] === 'delete_auto_save_backup' &&
        c[1].fileName === 'autosave-1765700000.zip',
    ),
  )
  assert.deepEqual(notices.at(-1), ['Deleted auto-save backup “autosave-1765700000.zip”.', false])
})

test('Quick-Launch Modes render pills, apply Photo Studio / Co-op launch rules, and pass mode args for Desktop shortcuts', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  const calls = []
  const notices = []
  const launched = []
  const selectedTabs = []
  const vmState = {
    config: {
      paths: { dataDir: 'X:\\Isolated' },
      launch: {
        coopMode: 'off',
        photoExport: false,
        perfOverlay: true,
      },
    },
    tab: 'Play',
    quickLaunchMode: 'standard',
    process: undefined,
    starting: false,
    stopping: false,
    updateInstalling: false,
    icons,
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    isBusyProcess: () => false,
    selectTab(nextTab) {
      selectedTabs.push(nextTab)
      vmState.tab = nextTab
    },
    setNotice(msg, err = false) {
      notices.push([msg, err])
    },
    async launchProcess(kind, configOverride) {
      launched.push([kind, configOverride])
    },
    async invoke(cmd, args) {
      calls.push([cmd, args ? { ...args } : undefined])
      if (cmd === 'create_desktop_shortcut') {
        const name =
          args?.mode === 'coop'
            ? 'Absinth (Co-op).lnk'
            : args?.mode === 'photo'
              ? 'Absinth (Photo Studio).lnk'
              : 'Absinth.lnk'
        return { path: `C:\\Users\\player\\Desktop\\${name}` }
      }
      return null
    },
  }
  runInNewContext(
    compileMainFunctions([
      'quickLaunchShortcutFile',
      'renderQuickLaunchBarInner',
      'renderQuickLaunchBar',
      'effectiveConfigForLaunchMode',
      'launchForMode',
      'runAction',
    ]),
    vmState,
  )

  // 1. Standard mode renders all 3 mode pills and Standard shortcut metadata.
  const stdHtml = vmState.renderQuickLaunchBar()
  assert.ok(stdHtml.includes('id="play-quick-launch"'))
  assert.match(stdHtml, /id="quick-mode-standard"[^>]*aria-checked="true"/)
  assert.match(stdHtml, /id="quick-mode-coop"[^>]*aria-checked="false"/)
  assert.match(stdHtml, /id="quick-mode-photo"[^>]*aria-checked="false"/)
  assert.ok(stdHtml.includes('data-action="create-desktop-shortcut" data-launch-mode="standard"'))
  assert.ok(stdHtml.includes('Absinth.lnk'))

  // 2. Co-op mode hint & behavior when coopMode is off vs active.
  vmState.quickLaunchMode = 'coop'
  const coopOffHtml = vmState.renderQuickLaunchBar()
  assert.match(coopOffHtml, /id="quick-mode-coop"[^>]*aria-checked="true"/)
  assert.ok(coopOffHtml.includes('data-launch-mode="coop"'))
  assert.ok(coopOffHtml.includes('Absinth (Co-op).lnk'))
  assert.ok(coopOffHtml.includes('Opens Co-op setup when Co-op is turned off.'))

  await vmState.launchForMode('coop')
  assert.deepEqual(selectedTabs.splice(0), ['Coop'])
  assert.equal(launched.length, 0)
  assert.ok(notices.at(-1)[0].includes('Co-op'))

  vmState.tab = 'Play'
  vmState.config.launch.coopMode = 'host'
  const coopActiveHtml = vmState.renderQuickLaunchBar()
  assert.ok(coopActiveHtml.includes('Uses your configured Co-op session.'))
  await vmState.launchForMode('coop')
  assert.equal(launched.length, 1)
  assert.equal(launched[0][0], 'play')
  assert.equal(launched[0][1].launch.coopMode, 'host')

  // 3. Photo Studio mode enforces photoExport = true & perfOverlay = false without mutating saved config.
  vmState.quickLaunchMode = 'photo'
  const photoHtml = vmState.renderQuickLaunchBar()
  assert.match(photoHtml, /id="quick-mode-photo"[^>]*aria-checked="true"/)
  assert.ok(photoHtml.includes('data-launch-mode="photo"'))
  assert.ok(photoHtml.includes('Absinth (Photo Studio).lnk'))
  assert.ok(photoHtml.includes('Enables Photo Export and hides the F9 overlay for clean shoots.'))

  launched.length = 0
  await vmState.launchForMode('photo')
  assert.equal(launched.length, 1)
  assert.equal(launched[0][0], 'play')
  assert.equal(launched[0][1].launch.photoExport, true)
  assert.equal(launched[0][1].launch.perfOverlay, false)
  assert.equal(vmState.config.launch.photoExport, false, 'saved photoExport must not be mutated')
  assert.equal(vmState.config.launch.perfOverlay, true, 'saved perfOverlay must not be mutated')

  // 4. Desktop shortcut creation passes mode arg for standard / coop / photo, and stays backwards-compatible when omitted.
  for (const mode of ['standard', 'coop', 'photo']) {
    await vmState.runAction('create-desktop-shortcut', { dataset: { launchMode: mode } })
  }
  await vmState.runAction('create-desktop-shortcut')
  assert.deepEqual(calls, [
    ['create_desktop_shortcut', { mode: 'standard' }],
    ['create_desktop_shortcut', { mode: 'coop' }],
    ['create_desktop_shortcut', { mode: 'photo' }],
    ['create_desktop_shortcut', undefined],
  ])

  // 5. Localization across all 12 locales with zero VODKA regressions.
  for (const code of languages) {
    await setLanguage(code, null)
    for (const key of ['Quick-Launch Mode', 'Photo Studio', 'Create Shortcut', 'Play Photo Studio']) {
      const translated = t(key)
      assert.ok(translated.trim(), `${code}: ${key}`)
      assert.doesNotMatch(translated, /\bVODKA\b/, `${code}: ${key}`)
    }
  }
  await setLanguage('en', null)
})

test('Console Live Search filters lines, highlights WARN/ERROR severity, and cycles Prev/Next error jumps cleanly', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)

  function createFakeEl(tag = 'div') {
    const classes = new Set()
    const node = {
      tagName: tag.toUpperCase(),
      _className: '',
      get className() {
        return [...classes].join(' ')
      },
      set className(val) {
        classes.clear()
        for (const cls of String(val ?? '').split(/\s+/).filter(Boolean)) classes.add(cls)
      },
      classList: {
        add: (...names) => names.forEach(n => classes.add(n)),
        remove: (...names) => names.forEach(n => classes.delete(n)),
        contains: name => classes.has(name),
      },
      dataset: {},
      children: [],
      textContent: '',
      innerHTML: '',
      hidden: false,
      disabled: false,
      scrollTop: 0,
      scrollHeight: 400,
      scrolledWith: [],
      get childElementCount() {
        return this.children.length
      },
      get firstElementChild() {
        return this.children[0] ?? null
      },
      append(...items) {
        for (const item of items) {
          if (item && item._isFragment) {
            this.append(...item.children)
          } else {
            item.parentNode = this
            this.children.push(item)
          }
        }
      },
      replaceChildren() {
        this.children = []
        this.innerHTML = ''
      },
      remove() {
        if (!this.parentNode) return
        const idx = this.parentNode.children.indexOf(this)
        if (idx >= 0) this.parentNode.children.splice(idx, 1)
      },
      querySelector(sel) {
        return this.querySelectorAll(sel)[0] ?? null
      },
      querySelectorAll(sel) {
        const wanted = sel.split('.').filter(Boolean)
        return this.children.filter(child => wanted.every(cls => child.classList.contains(cls)))
      },
      scrollIntoView(opts) {
        this.scrolledWith.push(opts)
      },
    }
    return node
  }

  const elements = {
    'log-console': createFakeEl('div'),
    'console-search': Object.assign(createFakeEl('input'), { value: '', focused: false, focus() { this.focused = true } }),
    'console-search-clear': createFakeEl('button'),
    'console-match-count': createFakeEl('span'),
    'console-error-count': createFakeEl('span'),
    'console-prev-error': createFakeEl('button'),
    'console-next-error': createFakeEl('button'),
    'jump-latest': createFakeEl('button'),
  }
  elements['jump-latest'].hidden = true

  const sampleLogs = [
    { source: 'stdout', category: 'game', timestamp: '12:00:01', text: 'INFO Absinth booted cleanly (0 errors)' },
    { source: 'stderr', category: 'game', timestamp: '12:00:02', text: 'WARN texture pool near budget' },
    { source: 'stderr', category: 'game', timestamp: '12:00:03', text: 'ERROR failed to open pak0.rpf' },
    { source: 'stdout', category: 'shaders', timestamp: '12:00:04', text: 'warning: shader cache rebuild recommended' },
    { source: 'stderr', category: 'shaders', timestamp: '12:00:05', text: 'DXIL translate failed: invalid op' },
    { source: 'stderr', category: 'game', timestamp: '12:00:06', text: "thread 'main' panicked at crates/larp/src/main.rs:42" },
    { source: 'stdout', category: 'game', timestamp: '12:00:07', text: 'unhandled exception 0xC0000005' },
    { source: 'stdout', category: 'game', timestamp: '12:00:08', text: 'synthetic level error', level: 'error' },
  ]

  const vmState = {
    document: {
      createElement: tag => createFakeEl(tag),
      createDocumentFragment: () => ({ _isFragment: true, children: [], append(...items) { this.children.push(...items) } }),
    },
    MAX_LOG_LINES: 8000,
    logLines: sampleLogs,
    logFilter: 'all',
    consoleSearch: '',
    consoleErrorJumpIndex: -1,
    autoScroll: true,
    icons,
    t,
    esc,
    tx: (...args) => esc(t(...args)),
    renderChoices,
    renderSwitch,
    renderCrashAnalyzerCard: () => '',
    crashAnalyzerViewState: () => ({}),
    el: id => elements[id] ?? null,
    setAutoScroll(next) {
      vmState.autoScroll = next
    },
    setNotice() {},
    updateConsoleFilterCounts() {},
  }
  runInNewContext(
    compileMainFunctions([
      'classifyLogSeverity',
      'lineMatchesConsoleQuery',
      'filteredLogs',
      'logFilterCounts',
      'createLogRowElement',
      'updateConsoleToolbarMeta',
      'jumpConsoleError',
      'renderConsole',
      'appendConsoleLines',
      'runAction',
    ]),
    vmState,
  )

  // 1. Severity classification detects errors, warnings, and clean info lines accurately.
  assert.equal(vmState.classifyLogSeverity(sampleLogs[0]), 'info')
  assert.equal(vmState.classifyLogSeverity(sampleLogs[1]), 'warn')
  assert.equal(vmState.classifyLogSeverity(sampleLogs[2]), 'error')
  assert.equal(vmState.classifyLogSeverity(sampleLogs[3]), 'warn')
  assert.equal(vmState.classifyLogSeverity(sampleLogs[4]), 'error')
  assert.equal(vmState.classifyLogSeverity(sampleLogs[5]), 'error')
  assert.equal(vmState.classifyLogSeverity(sampleLogs[6]), 'error')
  assert.equal(vmState.classifyLogSeverity(sampleLogs[7]), 'error')

  // 2. renderConsole renders search input, clear button, match counter, error pill, and Prev/Next error controls.
  const consoleHtml = vmState.renderConsole()
  assert.ok(consoleHtml.includes('id="console-search"'))
  assert.ok(consoleHtml.includes('id="console-search-clear"'))
  assert.ok(consoleHtml.includes('id="console-match-count"'))
  assert.ok(consoleHtml.includes('id="console-error-count"'))
  assert.ok(consoleHtml.includes('id="console-prev-error"'))
  assert.ok(consoleHtml.includes('data-action="console-prev-error"'))
  assert.ok(consoleHtml.includes('id="console-next-error"'))
  assert.ok(consoleHtml.includes('data-action="console-next-error"'))

  // 3. Initial full render marks .log-line.is-error / .log-line.is-warn and populates error pill (5 errors).
  vmState.appendConsoleLines(sampleLogs, true)
  const out = elements['log-console']
  assert.equal(out.children.length, 8)
  assert.ok(out.children[1].classList.contains('log-line') && out.children[1].classList.contains('is-warn'))
  assert.ok(out.children[2].classList.contains('log-line') && out.children[2].classList.contains('is-error'))
  assert.equal(elements['console-match-count'].hidden, true)
  assert.equal(elements['console-search-clear'].hidden, true)
  assert.equal(elements['console-error-count'].hidden, false)
  assert.equal(elements['console-error-count'].textContent, '5 errors')
  assert.equal(elements['console-prev-error'].disabled, false)
  assert.equal(elements['console-next-error'].disabled, false)

  // 4. Case-insensitive live search narrows displayed rows, updates match count, and updates error count to 1 error.
  vmState.consoleSearch = 'SHADER'
  vmState.appendConsoleLines(sampleLogs, true)
  assert.equal(out.children.length, 1)
  assert.ok(out.children[0].classList.contains('is-warn'))
  assert.equal(elements['console-match-count'].hidden, false)
  assert.equal(elements['console-match-count'].textContent, '1 match')
  assert.equal(elements['console-search-clear'].hidden, false)
  assert.equal(elements['console-error-count'].hidden, true)
  assert.equal(elements['console-prev-error'].disabled, true)
  assert.equal(elements['console-next-error'].disabled, true)

  // 5. Search matching 2 error rows enables Prev/Next Error jump, highlights .is-jump-target, and scrolls centered.
  vmState.consoleSearch = 'FAILED'
  vmState.appendConsoleLines(sampleLogs, true)
  assert.equal(out.children.length, 2)
  assert.equal(elements['console-match-count'].textContent, '2 matches')
  assert.equal(elements['console-error-count'].hidden, false)
  assert.equal(elements['console-error-count'].textContent, '2 errors')

  await vmState.runAction('console-next-error')
  assert.equal(vmState.consoleErrorJumpIndex, 0)
  assert.equal(out.children[0].classList.contains('is-jump-target'), true)
  assert.equal(out.children[1].classList.contains('is-jump-target'), false)
  assert.equal(out.children[0].scrolledWith.at(-1)?.block, 'center')
  assert.equal(vmState.autoScroll, false)
  assert.equal(elements['console-error-count'].textContent, '2 errors (1/2)')

  await vmState.runAction('console-next-error')
  assert.equal(vmState.consoleErrorJumpIndex, 1)
  assert.equal(out.children[0].classList.contains('is-jump-target'), false)
  assert.equal(out.children[1].classList.contains('is-jump-target'), true)
  assert.equal(out.children[1].scrolledWith.at(-1)?.block, 'center')
  assert.equal(elements['console-error-count'].textContent, '2 errors (2/2)')

  // Wrapping forward and backward.
  await vmState.runAction('console-next-error')
  assert.equal(vmState.consoleErrorJumpIndex, 0)
  await vmState.runAction('console-prev-error')
  assert.equal(vmState.consoleErrorJumpIndex, 1)

  // 6. Category filter ("shaders") works seamlessly alongside cleared search and shows "1 error".
  await vmState.runAction('console-clear-search')
  assert.equal(vmState.consoleSearch, '')
  assert.equal(elements['console-search'].focused, true)
  vmState.logFilter = 'shaders'
  vmState.appendConsoleLines(sampleLogs, true)
  assert.equal(out.children.length, 2)
  assert.equal(elements['console-error-count'].textContent, '1 error')

  // 7. Non-matching search displays localized empty message.
  vmState.consoleSearch = 'zzz-nonexistent'
  vmState.appendConsoleLines(sampleLogs, true)
  assert.equal(out.children.length, 0)
  assert.ok(out.innerHTML.includes('No log lines match “zzz-nonexistent”.'))
  assert.equal(elements['console-match-count'].textContent, '0 matches')

  // 8. All Console search & error jump strings localize across all 12 locales with zero VODKA leaks.
  for (const code of languages) {
    await setLanguage(code, null)
    for (const key of ['Search console output…', 'Previous error', 'Next error', '1 error', '{0} errors', '{0} matches']) {
      const translated = t(key, 3)
      assert.ok(translated.trim(), `${code}: ${key}`)
      assert.doesNotMatch(translated, /\bVODKA\b/, `${code}: ${key}`)
    }
  }
  await setLanguage('en', null)
})

test('Upstream PR #1287 HDR sliders & PR #2064 missing game DLL diagnostics integrate cleanly across all 12 locales', async () => {
  // 1. HDR sliders sit between HDR10 and Absinth's preserved HDR UI brightness selector.
  assert.deepEqual(hdrSliderFields, ['hdr_peak_brightness', 'hdr_black_level', 'hdr_brightness'])
  const hdrAt = graphicsTabFields.indexOf('hdr')
  assert.ok(hdrAt >= 0)
  assert.deepEqual(graphicsTabFields.slice(hdrAt + 1, hdrAt + 4), hdrSliderFields)
  assert.equal(graphicsTabFields[hdrAt + 4], 'hdr_paper_white')

  // 2. PC Setup requires all four title DLLs from PR #2064.
  const pcsetup = read('../src-tauri/src/pcsetup.rs')
  for (const dll of ['XboxBvhBuilder.dll', 'amd_fidelityfx_loader_xbox.dll', 'libHttpClient.GDK.dll', 'Bink2Scarlett.dll']) {
    assert.ok(pcsetup.includes(`"${dll}"`), `pcsetup.rs missing ${dll}`)
  }

  // 3. All new HDR and missing-DLL strings exist in all 12 locales with exact {0} parity and zero VODKA leaks.
  const plainKeys = [
    'HDR peak brightness',
    'HDR black level',
    'HDR brightness',
    'Set this to the peak brightness of your display.',
    'Lower gives deeper blacks. Raise it if shadows lose detail.',
    'Overall brightness of the picture in HDR.',
    'Turn on HDR10 above to adjust this.',
  ]
  const argKeys = [
    ['{0} nits', '1000'],
    ['Missing game DLL {0} in your game folder (0xC0000409). Re-copy your game dump.', 'XboxBvhBuilder.dll'],
  ]
  for (const code of languages) {
    await setLanguage(code, null)
    for (const key of plainKeys) {
      const translated = t(key)
      assert.ok(translated.trim(), `${code}: ${key}`)
      assert.notEqual(translated, key, `${code}: untranslated ${key}`)
      assert.doesNotMatch(translated, /\bVODKA\b/, `${code}: ${key}`)
    }
    for (const [key, sample] of argKeys) {
      const translated = t(key, sample)
      assert.ok(translated.includes(sample), `${code}: missing placeholder in ${key}`)
      assert.doesNotMatch(translated, /\{0\}/, `${code}: unresolved placeholder in ${key}`)
      assert.doesNotMatch(translated, /\bVODKA\b/, `${code}: ${key}`)
    }
    const diag = backendText('Missing game DLL XboxBvhBuilder.dll in your game folder (0xC0000409). Re-copy your game dump.')
    assert.ok(diag.includes('XboxBvhBuilder.dll') && diag.includes('0xC0000409'), `${code}: backendText`)
    assert.doesNotMatch(diag, /\bVODKA\b/, `${code}: backendText`)
  }
  await setLanguage('en', null)
})
