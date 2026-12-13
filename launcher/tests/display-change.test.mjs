import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'

// Run PC Setup and the display read on focus against deferred IPC: a refresh rate fixed in Windows must reach the checks.
const main = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest)
const names = [
  'refreshDisplay', 'refreshSetup', 'refreshPcChecks', 'updateSetupBadge', 'applySetupFix', 'isBulkSetupFix',
  'renderSetupRow', 'renderSetup', 'runAction',
]
const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
assert.equal(functions.length, names.length)
const source = ts.transpileModule(functions.map(node => node.getText(main)).join('\n'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
}).outputText

const display = hz => ({ name: 'AOC 24G2', width: 1920, height: 1080, refreshHz: hz, maxRefreshHz: 144 })
// The row `pcsetup::refresh_check` reports for that display.
const refreshRow = hz => hz < 144
  ? { id: 'refresh', title: 'Display refresh rate', status: 'warn', detail: `AOC 24G2 runs at ${hz} Hz, but 144 Hz is available at this resolution.`, fix: 'Open display settings', admin: false, reboot: false }
  : { id: 'refresh', title: 'Display refresh rate', status: 'ok', detail: `AOC 24G2 runs at ${hz} Hz.`, fix: null, admin: false, reboot: false }
const format = (key, ...args) => key.replace(/\{(\d+)\}/g, (_, i) => String(args[i]))
const commands = requests => requests.map(request => request.command)

function fixture({ hz = 60, checks = [refreshRow(hz)], tab = 'Setup' } = {}) {
  const requests = []
  const badge = { hidden: true, textContent: '' }
  const state = {
    tab, settingsTab: 'graphics', hardware: { gpu: 'GPU', display: display(hz) }, displayRequest: 0,
    config: { paths: {}, launch: { console: 'default' } }, autoPlayPending: false,
    setupChecks: checks, setupLoading: false, setupRerun: false, setupBusy: null, setupResults: {},
    icons: { refresh: '', check: '' }, t: format, tx: format, esc: String, backendText: String,
    settingValue: () => 'default', renderSaves: () => '', refreshSaveSources: async () => {},
    updateQuickGraphics() {}, drawSettingsTabContent() {}, setNotice() {},
    el: id => (id === 'nav-badge-setup' ? badge : null),
    renderPane() { state.html = state.renderSetup() },
    invoke(command, args) {
      const request = Promise.withResolvers()
      requests.push({ command, args, ...request })
      return request.promise
    },
  }
  runInNewContext(source, state)
  state.updateSetupBadge()
  state.renderPane()
  return { state, requests, badge }
}

test('a refresh rate fixed in Windows clears the row, the pill and the nav badge', async () => {
  const { state, requests, badge } = fixture()
  assert.match(state.html, /1 to look at/)
  assert.equal(badge.hidden, false)
  // Open display settings checks again as soon as Windows Settings opens, before any change.
  const click = state.runAction('setup-fix', { dataset: { fix: 'refresh' } })
  assert.equal(requests[0].args.name, 'display-settings')
  requests[0].resolve()
  await tick()
  assert.deepEqual(commands(requests), ['open_link', 'pc_checks'])
  // Back in the launcher at 144 Hz while that run is still in flight.
  const focus = state.refreshDisplay()
  requests[2].resolve(display(144))
  await focus
  assert.equal(state.hardware.display.refreshHz, 144)
  assert.equal(requests.length, 3, 'no second run beside the one in flight')
  requests[1].resolve([refreshRow(60)])
  await click
  assert.deepEqual(commands(requests), ['open_link', 'pc_checks', 'display_info', 'pc_checks'])
  assert.match(state.html, /Checking…/)
  requests[3].resolve([refreshRow(144)])
  await tick()
  assert.equal(state.setupLoading, false)
  assert.match(state.html, /AOC 24G2 runs at 144 Hz\./)
  assert.match(state.html, /Checks complete/)
  assert.equal(badge.hidden, true)
  assert.equal(requests.length, 4, 'the extra run does not repeat')
})

test('requests during a run add one run after it, and callers wait as long as before', async () => {
  const { state, requests } = fixture()
  let firstDone = false
  const first = state.refreshPcChecks().then(() => { firstDone = true })
  // Asked three times while it runs: each call returns at once, as before.
  await Promise.all([state.refreshPcChecks(), state.refreshSetup(), state.refreshPcChecks()])
  assert.equal(firstDone, false)
  assert.deepEqual(commands(requests), ['pc_checks'])
  requests[0].resolve([refreshRow(60)])
  // The first caller waits for its own run only.
  await first
  assert.deepEqual(commands(requests), ['pc_checks', 'pc_checks'])
  assert.equal(state.setupLoading, true)
  // A request during the extra run adds one more, also when that run fails, then the checks stop.
  void state.refreshPcChecks()
  requests[1].reject('pc_checks failed')
  await tick()
  assert.equal(requests.length, 3)
  requests[2].resolve([refreshRow(60)])
  await tick()
  assert.equal(state.setupLoading, false)
  assert.equal(state.setupRerun, false)
  assert.equal(requests.length, 3)
  // Without a run in flight a call runs once.
  const idle = state.refreshPcChecks()
  requests[3].resolve([refreshRow(60)])
  await idle
  await tick()
  assert.equal(requests.length, 4)
})

test('focus reruns the checks only for a display change after they showed the refresh rate row', async () => {
  const same = fixture()
  const unchanged = same.state.refreshDisplay()
  same.requests[0].resolve(display(60))
  await unchanged
  await tick()
  assert.deepEqual(commands(same.requests), ['display_info'])

  // Not checked yet: Setup runs the checks when it opens or on Recheck.
  const none = fixture({ checks: [] })
  const first = none.state.refreshDisplay()
  none.requests[0].resolve(display(144))
  await first
  await tick()
  assert.deepEqual(commands(none.requests), ['display_info'])
  assert.equal(none.state.hardware.display.refreshHz, 144)

  // On another tab the nav badge follows too.
  const play = fixture({ tab: 'Play' })
  const away = play.state.refreshDisplay()
  play.requests[0].resolve(display(144))
  await away
  assert.deepEqual(commands(play.requests), ['display_info', 'pc_checks'])
  play.requests[1].resolve([refreshRow(144)])
  await tick()
  assert.equal(play.badge.hidden, true)
})
