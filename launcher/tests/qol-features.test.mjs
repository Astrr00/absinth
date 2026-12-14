import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { gameTabLaunchFields, graphicsTabFields, hdrSliderFields, launchFields } from '../src/controls.ts'
import { getLanguage, LAUNCHER_LANGUAGES, setLanguage, t } from '../src/i18n.ts'

registerHooks({
  resolve(specifier, context, next) {
    return next(
      specifier.startsWith('./locales/') || ['./i18n', './controls', './ui'].includes(specifier)
        ? specifier + '.ts'
        : specifier,
      context,
    )
  },
})

const { backendText } = await import('../src/backend-text.ts')
const { esc, renderSwitch } = await import('../src/ui.ts')
const read = file => readFileSync(new URL(file, import.meta.url), 'utf8')
const languages = LAUNCHER_LANGUAGES.map(([code]) => code).filter(code => !['en', 'auto'].includes(code))
globalThis.document = { documentElement: {} }

const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)

function compileMainFunctions(names, extra = '') {
  const nodes = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  assert.equal(nodes.length, names.length, `Missing functions from main.ts: ${names.join(', ')}`)
  return ts.transpileModule(nodes.map(n => n.getText(main)).join('\n') + extra, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText
}

test('Graphics tab exposes Overlay Position and Overlay Opacity right alongside F9 controls', () => {
  const perfIdx = graphicsTabFields.indexOf('perfOverlay')
  assert.equal(graphicsTabFields[perfIdx + 1], 'panel_scale')
  assert.equal(graphicsTabFields[perfIdx + 2], 'perfOverlayPos')
  assert.equal(graphicsTabFields[perfIdx + 3], 'perfOverlayOpacity')

  const pos = launchFields.find(f => f.key === 'perfOverlayPos')
  assert.equal(pos.control, 'select')
  assert.deepEqual(pos.choices.map(([v]) => v), ['top-left', 'top-right', 'bottom-left', 'bottom-right'])

  const opacity = launchFields.find(f => f.key === 'perfOverlayOpacity')
  assert.equal(opacity.control, 'range')
  assert.equal(opacity.min, 25)
  assert.equal(opacity.max, 100)
  assert.equal(opacity.unit, '%')

  const photo = launchFields.find(f => f.key === 'photoExport')
  assert.equal(photo.control, 'toggle')
  assert.ok(gameTabLaunchFields.includes('photoExport'))
})

test('Playtime formatting, VRAM check card, monitor select, and save profiles render safely', async () => {
  await setLanguage('en', null)
  const names = [
    'formatPlaytime',
    'formatMonitorLabel',
    'renderPlayStatusStripInner',
    'renderVramCardInner',
    'renderMonitorRow',
    'renderSaveProfilesSection',
    'renderLaunchFieldRow',
    'getFieldDimState',
    'launchChoiceLabel',
    'isLaunchModified',
    'isBusyProcess',
    'closeVramApp',
    'refreshVramUsage',
    'runAction',
  ]
  const calls = []
  const notices = []
  const state = {
    config: {
      paths: { dataDir: 'D:/Absinth/data' },
      launch: {
        monitor: 'auto',
        perfOverlayPos: 'top-left',
        perfOverlayOpacity: 85,
        photoExport: true,
        dsInput: 'auto',
      },
    },
    boot: {
      defaultLaunch: {
        monitor: 'auto',
        perfOverlayPos: 'top-left',
        perfOverlayOpacity: 85,
        photoExport: true,
      },
    },
    tab: 'Play',
    hdrSliderFields,
    process: undefined,
    starting: false,
    stopping: false,
    updateInstalling: false,
    playtime: null,
    monitors: [
      { deviceName: '\\\\.\\DISPLAY1', friendlyName: 'ASUS OLED', width: 3440, height: 1440, refreshHz: 240, isPrimary: true },
      { deviceName: '\\\\.\\DISPLAY2', friendlyName: 'LG IPS', width: 2560, height: 1440, refreshHz: 144, isPrimary: false },
    ],
    vramUsage: null,
    vramLoading: false,
    vramError: null,
    vramClosingPid: null,
    vramRequest: 0,
    saveProfiles: null,
    saveProfilesLoading: false,
    saveProfilesBusy: false,
    launchFields,
    dualsenseFields: [],
    packages: [],
    runtimesChecked: false,
    icons: { chevron: '', refresh: '', revert: '', folder: '', play: '' },
    t,
    tx: (...args) => esc(t(...args)),
    esc,
    backendText,
    getLanguage,
    renderSwitch,
    isNvidiaGpu: () => false,
    settingValue: () => 'default',
    updateVramCard() {},
    setNotice(text, error = false) { notices.push([text, error]) },
    async invoke(command, args) {
      calls.push([command, args ? { ...args } : undefined])
      if (command === 'close_vram_app') return { closed: true, message: 'Closed chrome.exe.' }
      if (command === 'vram_usage') return { totalUsedMb: 420, apps: [] }
      if (command === 'open_photos_folder') return { path: 'D:/Absinth/data/7952987A/Photos', count: 5 }
      if (command === 'create_desktop_shortcut') return { path: 'C:/Users/player/Desktop/Absinth (Quick Play).lnk' }
      return null
    },
  }
  runInNewContext(compileMainFunctions(names), state)

  // Playtime formatting across empty, seconds, minutes, hours, singular & plural sessions.
  assert.equal(state.formatPlaytime(null), 'No playtime recorded yet')
  assert.equal(state.formatPlaytime({ totalSecs: 0, sessionCount: 0, lastPlayedAt: null, lastSessionSecs: 0 }), 'No playtime recorded yet')
  assert.equal(state.formatPlaytime({ totalSecs: 45, sessionCount: 1, lastPlayedAt: 100, lastSessionSecs: 45 }), '45s · 1 session')
  assert.equal(state.formatPlaytime({ totalSecs: 780, sessionCount: 2, lastPlayedAt: 100, lastSessionSecs: 300 }), '13m · 2 sessions')
  assert.equal(state.formatPlaytime({ totalSecs: 15720, sessionCount: 12, lastPlayedAt: 100, lastSessionSecs: 1200 }), '4h 22m · 12 sessions')

  // Play status strip hides profile switcher with <= 1 profile and shows it with > 1 profile.
  state.playtime = { totalSecs: 15720, sessionCount: 12, lastPlayedAt: 100, lastSessionSecs: 1200 }
  state.saveProfiles = {
    activeId: 'default',
    profiles: [{ id: 'default', name: 'Default', createdAt: 1, lastUsedAt: 1, saveCount: 2 }],
  }
  const singleStrip = state.renderPlayStatusStripInner()
  assert.ok(singleStrip.includes('4h 22m · 12 sessions'))
  assert.ok(!singleStrip.includes('data-play-profile-switch'))

  state.saveProfiles.profiles.push({ id: 'modded', name: 'Modded', createdAt: 2, lastUsedAt: 2, saveCount: 1 })
  const multiStrip = state.renderPlayStatusStripInner()
  assert.ok(multiStrip.includes('data-play-profile-switch'))
  assert.ok(multiStrip.includes('Modded'))

  // VRAM card: compact when empty, lists closeable + manual apps when present, and refreshes after close.
  state.vramUsage = { totalUsedMb: 380, apps: [] }
  const cleanVram = state.renderVramCardInner()
  assert.ok(!cleanVram.includes('vram-app-list'))
  assert.ok(cleanVram.includes('380 MB'))

  state.vramUsage = {
    totalUsedMb: 1200,
    apps: [
      { pid: 1001, name: 'chrome.exe', vramMb: 512, canClose: true },
      { pid: 1002, name: 'headless.exe', vramMb: 64, canClose: false },
    ],
  }
  const busyVram = state.renderVramCardInner()
  assert.ok(busyVram.includes('data-action="vram-close" data-pid="1001" data-app-name="chrome.exe"'))
  assert.ok(busyVram.includes('headless.exe') && !busyVram.includes('data-pid="1002"'))
  await state.runAction('vram-close', { dataset: { pid: '1001', appName: 'chrome.exe' } })
  assert.deepEqual(calls.splice(0), [
    ['close_vram_app', { pid: 1001, expectedName: 'chrome.exe' }],
    ['vram_usage', undefined],
  ])
  assert.deepEqual(notices.splice(0), [['Closed chrome.exe.', false]])

  // Monitor select formats active displays and preserves disconnected saved device name.
  const autoMonHtml = state.renderMonitorRow()
  assert.ok(autoMonHtml.includes('ASUS OLED (3440×1440 · 240 Hz · Primary)'))
  assert.ok(autoMonHtml.includes('LG IPS (2560×1440 · 144 Hz)'))
  state.config.launch.monitor = '\\\\.\\DISPLAY9'
  const disconnectedMonHtml = state.renderMonitorRow()
  assert.ok(disconnectedMonHtml.includes('\\\\.\\DISPLAY9 (Disconnected)'))

  // Photo export row includes Open Photos Folder button + range slider renders for overlay opacity.
  const photoRow = state.renderLaunchFieldRow(launchFields.find(f => f.key === 'photoExport'))
  assert.ok(photoRow.includes('data-action="open-photos-folder"'))
  const opacityRow = state.renderLaunchFieldRow(launchFields.find(f => f.key === 'perfOverlayOpacity'))
  assert.ok(opacityRow.includes('data-option-range="perfOverlayOpacity"') && opacityRow.includes('85%'))

  await state.runAction('open-photos-folder')
  await state.runAction('create-desktop-shortcut')
  assert.deepEqual(calls.splice(0), [
    ['open_photos_folder', { config: state.config }],
    ['create_desktop_shortcut', undefined],
  ])
  assert.deepEqual(notices.splice(0), [
    ['Opened Photos folder (5 photos).', false],
    ['Desktop shortcut created: C:/Users/player/Desktop/Absinth (Quick Play).lnk', false],
  ])

  // Save profiles: default & active cannot be deleted; running game locks all actions.
  const profilesHtml = state.renderSaveProfilesSection()
  assert.match(profilesHtml, /data-action="profile-delete" data-profile-id="default" disabled/)
  assert.match(profilesHtml, /data-action="profile-switch" data-profile-id="modded">/)
  assert.match(profilesHtml, /data-action="profile-delete" data-profile-id="modded">/)
  state.process = { kind: 'play', active: true }
  const lockedHtml = state.renderSaveProfilesSection()
  assert.ok(lockedHtml.includes('Close Absinth before switching or modifying save profiles.'))
  assert.match(lockedHtml, /data-action="profile-create" disabled/)
  assert.match(lockedHtml, /data-action="profile-switch" data-profile-id="modded" disabled/)
})

test('MMCSS setup check and new backend messages localize in all 12 languages', async () => {
  const mmcssMessages = [
    'MMCSS audio service',
    'Enable MMCSS',
    'Multimedia Class Scheduler (MMCSS) is enabled (helps prevent audio crackling).',
    'Multimedia Class Scheduler (MMCSS) is disabled. Real-time audio threads cannot be prioritized, which can cause audio crackling in-game.',
    'MMCSS audio service enabled. Restart Windows to apply it.',
  ]
  for (const code of languages) {
    await setLanguage(code, null)
    for (const msg of mmcssMessages) {
      assert.notEqual(backendText(msg), msg, `${code}: ${msg}`)
    }
    const closed = backendText('Closed chrome.exe.')
    assert.ok(closed.includes('chrome.exe') && closed !== 'Closed chrome.exe.', code)
  }
  await setLanguage('en', null)
})

test('flushPendingWrites drains optionRangeSaveTimer and setLaunchOptionValue cancels stale timers', async () => {
  const cleared = []
  const saved = []
  const state = {
    colorSaveTimer: undefined,
    optionRangeSaveTimer: 42,
    bindingsSaveTimer: undefined,
    settingFlushTimer: undefined,
    configQueue: Promise.resolve(),
    settingsQueue: Promise.resolve(),
    bindingsQueue: Promise.resolve(),
    lastSaveFailure: null,
    config: { launch: { perfOverlayOpacity: 60 } },
    launchFields,
    t,
    getLanguage,
    launchChoiceLabel: label => label,
    formatChoiceLabel: value => value,
    refreshSettingsViewPreservingFocus() {},
    flushSettingWrites() {},
    window: { clearTimeout: id => cleared.push(id) },
    async saveConfig(note) { saved.push(note ?? 'flush') },
  }
  runInNewContext(compileMainFunctions(['flushPendingWrites', 'setLaunchOptionValue']), state)

  await state.flushPendingWrites()
  assert.deepEqual(cleared.splice(0), [42])
  assert.equal(state.optionRangeSaveTimer, undefined)
  assert.deepEqual(saved.splice(0), ['flush'])

  state.optionRangeSaveTimer = 77
  state.setLaunchOptionValue('perfOverlayOpacity', 85)
  assert.deepEqual(cleared.splice(0), [77])
  assert.equal(state.optionRangeSaveTimer, undefined)
  assert.equal(state.config.launch.perfOverlayOpacity, 85)
  assert.deepEqual(saved.splice(0), ['Overlay Opacity: 85%'])
})
