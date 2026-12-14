import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { advancedEngineFields, launchFields } from '../src/controls.ts'

// Run the launcher's start, stop and status handling against fake IPC (#1133).
const file = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true)
const names = ['takeAutoPlay', 'launchProcess', 'stopProcess', 'applySetupFix', 'applyAllSetupFixes', 'isBulkSetupFix',
  'isBusyProcess', 'setLaunchOptionValue', 'launchChoiceLabel']
const functions = file.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
assert.equal(functions.length, names.length)
function findStatusListener(node) {
  if (ts.isCallExpression(node) && node.expression.getText(file) === 'listen' &&
    ts.isStringLiteral(node.arguments[0]) && node.arguments[0].text === 'process-status') return node.arguments[1]
  return ts.forEachChild(node, findStatusListener)
}
const listener = findStatusListener(file)
const source = ts.transpileModule(functions.map(node => node.getText(file)).join('\n') + '\nvar onStatus = ' + listener.getText(file), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
}).outputText

function fixture({ playAfterShaders = true } = {}) {
  const started = []
  const state = {
    process: undefined, starting: false, stopping: false, runtimeBusy: false, modsBusy: false, saveProfilesBusy: false,
    updateInstalling: false, updateRevision: 0, cacheEdit: undefined, setupBusy: null, setupResults: {},
    tab: 'Play', autoPlayPending: false, shaderResult: undefined, shaderStats: {}, telemetry: {}, pathStates: {},
    config: { launch: { playAfterShaders, anisotropy: 'default', skipIntro: false } },
    launchFields, optionRangeSaveTimer: undefined, window: { clearTimeout() {} }, getLanguage: () => 'en',
    saveConfig: async () => {}, refreshSettingsViewPreservingFocus() {},
    started, failStart: false, failFix: false, setupChecks: [], notices: [],
    pathsReady: () => true, resetLiveMetrics() {}, updateChrome() {}, renderPane() {},
    setNotice(text, error = false) { state.notices.push([text, error]) },
    refineFailureNotice: status => ({ text: status.message, actions: [] }), refreshSettings() {}, refreshAchievements() {},
    updatePlayStatusStrip() {}, drawSettingsTabContent() {}, refreshPlaytime() {}, refreshSaveProfiles() {}, refreshVramUsage() {},
    refreshBindings() {},
    flushPendingWrites: async () => {}, changePath: async () => true, t: String, backendText: String,
    refreshSetup: async () => {},
    async invoke(command, args) {
      if (command === 'start_process') {
        if (state.failStart) throw new Error('start failed')
        started.push(args.kind)
      } else if (command === 'pc_fix') {
        if (state.failFix) throw 'Could not fix ' + args.id
        return 'Fixed ' + args.id
      } else {
        assert.ok(['stop_process', 'open_link'].includes(command), command)
      }
    },
  }
  runInNewContext(source, state)
  return state
}

const status = (kind, active, extra = {}) => ({
  kind, active, message: active ? 'Preparing shaders' : 'Prepare Shaders finished',
  done: null, total: null, failed: false, cancelled: false, startupError: null, ...extra,
})

async function prepare(s, finished = status('shaders', false), during = () => {}) {
  await s.launchProcess('shaders')
  s.onStatus({ payload: status('shaders', true) })
  await during(s)
  s.onStatus({ payload: finished })
  await tick()
  return s.started
}

test('Play starts like the Play button after a successful preparation, also in compatibility mode', async () => {
  for (const message of ['Prepare Shaders finished', 'Shader translation finished in compatibility mode']) {
    const s = fixture()
    assert.deepEqual(await prepare(s, status('shaders', false, { message })), ['shaders', 'play'], message)
    assert.equal(s.autoPlayPending, false)
  }
  // The switch in the progress box can still be turned on while shaders are prepared.
  const late = fixture({ playAfterShaders: false })
  assert.deepEqual(await prepare(late, undefined, s => { s.config.launch.playAfterShaders = true }), ['shaders', 'play'])
})

test('Play never follows a failure, a cancel, a PC Setup action, an update or the switch turned off', async () => {
  for (const [name, finished, during] of [
    ['failed', status('shaders', false, { failed: true, message: 'Prepare Shaders failed' })],
    ['cancelled', status('shaders', false, { cancelled: true, message: 'Operation canceled' })],
    ['stopped', undefined, s => s.stopProcess()],
    ['PC Setup fix', undefined, s => s.applySetupFix('gpu')],
    ['PC Setup busy', undefined, s => { s.setupBusy = 'pagefile' }],
    ['update', undefined, s => { s.updateInstalling = true }],
    ['switch off', undefined, s => { s.config.launch.playAfterShaders = false }],
  ]) {
    const s = fixture()
    assert.deepEqual(await prepare(s, finished, during), ['shaders'], name)
    assert.equal(s.autoPlayPending, false, name)
  }
})

const setupNote = 'This preparation will not start the game, because PC Setup was used.'
const anisoNote = 'This preparation will not start the game, because anisotropic filtering was changed.'

test('changing anisotropy during shader preparation cancels auto-Play with a notice', async () => {
  const s = fixture()
  assert.deepEqual(await prepare(s, undefined, s => {
    s.setLaunchOptionValue('anisotropy', '8')
    assert.equal(s.autoPlayPending, false)
    assert.deepEqual(s.notices.at(-1), [anisoNote, false])
    // A second change after cancellation does not repeat the notice.
    s.setLaunchOptionValue('anisotropy', '16')
  }), ['shaders'])
  assert.equal(s.notices.filter(([text]) => text === anisoNote).length, 1)
  assert.equal(s.config.launch.anisotropy, '16')

  // Unrelated launch options or re-selecting the same anisotropy do not cancel auto-Play.
  const same = fixture()
  assert.deepEqual(await prepare(same, undefined, s => {
    s.setLaunchOptionValue('anisotropy', 'default')
    s.setLaunchOptionValue('skipIntro', true)
  }), ['shaders', 'play'])
  assert.ok(!same.notices.some(([text]) => text === anisoNote))

  // No notice when idle or when playAfterShaders is turned off.
  const idle = fixture()
  idle.setLaunchOptionValue('anisotropy', '4')
  const off = fixture({ playAfterShaders: false })
  assert.deepEqual(await prepare(off, undefined, s => s.setLaunchOptionValue('anisotropy', '4')), ['shaders'])
  for (const state of [idle, off]) assert.ok(!state.notices.some(([text]) => text === anisoNote))
})

test('a PC Setup action during a preparation says that the preparation will not start the game', async () => {
  // Links and Windows pages too: any action cancels Play, so each says so.
  for (const id of ['gpu', 'driver', 'refresh', 'pagefile']) {
    const s = fixture()
    assert.deepEqual(await prepare(s, undefined, async s => {
      await s.applySetupFix(id)
      assert.deepEqual(s.notices.at(-1), [setupNote, false], id)
      await s.applySetupFix(id)
    }), ['shaders'], id)
    assert.equal(s.notices.filter(([text]) => text === setupNote).length, 1, 'said once: ' + id)
  }
  // Nothing to say without a preparation, or when Play was not set to follow it.
  const idle = fixture()
  await idle.applySetupFix('gpu')
  const off = fixture({ playAfterShaders: false })
  assert.deepEqual(await prepare(off, undefined, s => s.applySetupFix('gpu')), ['shaders'])
  for (const s of [idle, off]) assert.ok(!s.notices.some(([text]) => text === setupNote))
})

test('Apply all repeats the note in its result, which replaces the first fix\'s notice', async () => {
  const checks = [{ id: 'pagefile', fix: 'Fix', reboot: true }, { id: 'hags', fix: 'Fix' }, { id: 'gpu', fix: 'Open' }]
  for (const failFix of [false, true]) {
    const s = fixture()
    Object.assign(s, { setupChecks: checks, failFix })
    assert.deepEqual(await prepare(s, undefined, s => s.applyAllSetupFixes()), ['shaders'])
    const result = failFix
      ? ['Could not fix pagefile\nCould not fix hags\n' + setupNote, true]
      : ['Recommended fixes applied. Restart Windows so the pagefile / GPU scheduling changes take effect.\n' + setupNote, false]
    // Cleared at the start, the first fix's note, the result, then the finished preparation.
    assert.deepEqual(s.notices.slice(1, 3), [[setupNote, false], result], String(failFix))
    assert.equal(s.notices.length, 4)
  }
  const idle = fixture()
  idle.setupChecks = checks
  await idle.applyAllSetupFixes()
  assert.deepEqual(idle.notices, [['Recommended fixes applied. Restart Windows so the pagefile / GPU scheduling changes take effect.', false]])
})

test('only a preparation started here leads to Play, and any other start cancels it', async () => {
  const s = fixture()
  s.onStatus({ payload: status('shaders', false) })
  await tick()
  assert.deepEqual(s.started, [], 'a status the launcher did not start')
  for (const kind of ['play', 'profile']) {
    await s.launchProcess(kind)
    s.onStatus({ payload: status(kind, false, { message: 'finished' }) })
    await tick()
  }
  assert.deepEqual(s.started, ['play', 'profile'])
  s.autoPlayPending = true
  await s.launchProcess('play')
  assert.equal(s.autoPlayPending, false, 'Play started by hand')
  s.failStart = true
  await s.launchProcess('shaders')
  assert.equal(s.autoPlayPending, false, 'a preparation that never started')
})

test('the switch sits below Shader preparation and in the shader progress box', () => {
  const field = launchFields.find(f => f.key === 'playAfterShaders')
  assert.equal(field.control, 'toggle')
  assert.equal(field.label, 'Play after preparing shaders')
  assert.equal(advancedEngineFields[advancedEngineFields.indexOf('prepareMode') + 1], 'playAfterShaders')
  const play = file.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'renderPlay').getText(file)
  const drawer = play.slice(play.indexOf('id="shader-drawer"'), play.indexOf('class="quick-card"'))
  assert.ok(drawer.includes("renderSwitch('option', 'playAfterShaders', 'Play after preparing shaders', config.launch.playAfterShaders)"))
})
