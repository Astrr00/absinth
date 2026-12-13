import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { setImmediate as tick } from 'node:timers/promises'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'

// Run the launcher's window sync against a fake Tauri window (#1150).
const read = file => readFileSync(new URL(file, import.meta.url), 'utf8')
const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
const sync = main.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'syncWindowMaxState')
const source = ts.transpileModule(sync.getText(main), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
}).outputText

function fixture({ maximized = false, minimized = false, saved = false, fail = false } = {}) {
  const saves = []
  const window = { maximized, minimized }
  const state = {
    windowStateRequest: 0, updateInstalling: false, configQueue: Promise.resolve(),
    config: { window: { maximized: saved } },
    icons: { winMax: 'max', winRestore: 'restore' }, t: String, el: () => null,
    getCurrentWindow: () => ({
      isMaximized: async () => window.maximized,
      isMinimized: async () => window.minimized,
    }),
    // Only the flag goes to the backend, never this copy of the other settings, and a failure is silent.
    saveConfig: () => assert.fail('the whole config was saved'),
    setNotice: () => assert.fail('a notice was shown'),
    async invoke(command, args) {
      assert.equal(command, 'save_window_state')
      assert.deepEqual(Object.keys(args), ['maximized'])
      saves.push(args.maximized)
      if (fail) throw 'Access is denied. (os error 5)'
    },
  }
  runInNewContext(source, state)
  // The write waits in the config queue, so wait for that too.
  const sync = async () => {
    await state.syncWindowMaxState()
    await state.configQueue
  }
  return { state, saves, window, sync }
}

test('maximizing and restoring save only the flag, once, for the next start', async () => {
  const { state, saves, window, sync } = fixture()
  await sync()
  assert.deepEqual(saves, [], 'a normal window matches the default')
  window.maximized = true
  // The button and the resize event both sync. Only one save follows.
  await Promise.all([sync(), sync()])
  assert.deepEqual(saves, [true])
  assert.equal(state.config.window.maximized, true)
  await sync()
  assert.deepEqual(saves, [true])
  window.maximized = false
  await sync()
  assert.deepEqual(saves, [true, false])
})

test('a window opened maximized from the saved state is not saved again', async () => {
  const { saves, sync } = fixture({ maximized: true, saved: true })
  await sync()
  assert.deepEqual(saves, [])
})

test('the flag follows config saves queued before it, and a failed write stays silent', async () => {
  const { state, saves, window, sync } = fixture({ fail: true })
  // A config save still running wrote its snapshot with the old flag. The flag must come after it.
  let release
  state.configQueue = new Promise(resolve => { release = resolve }).then(() => { saves.push('config') })
  window.maximized = true
  const done = sync()
  await tick()
  assert.deepEqual(saves, [])
  release()
  await done
  assert.deepEqual(saves, ['config', true])
  // A read-only file or an update that started: the window keeps its state, and later saves still run.
  assert.equal(state.config.window.maximized, true)
  await state.configQueue
})

test('minimizing and installing an update keep the saved state', async () => {
  // Minimized (Auto-minimize while playing included), the window reports it is not maximized.
  const minimized = fixture({ minimized: true, saved: true })
  await minimized.sync()
  assert.deepEqual(minimized.saves, [])
  assert.equal(minimized.state.config.window.maximized, true)
  // Restored, the real state counts again.
  minimized.window.minimized = false
  await minimized.sync()
  assert.deepEqual(minimized.saves, [false])

  const updating = fixture({ maximized: true })
  updating.state.updateInstalling = true
  await updating.sync()
  await tick()
  assert.deepEqual(updating.saves, [])
  assert.equal(updating.state.config.window.maximized, false)
})

test('the backend saves the flag under the settings lock onto the file as it is now', () => {
  const rust = read('../src-tauri/src/main.rs')
  const [, command] = rust.match(/fn save_window_state\(state: State<'_, Launcher>, maximized: bool\) -> Reply<\(\)> \{(.*?)\r?\n\}/s)
  assert.ok(command.includes('settings_write(&state.settings_io)?'))
  assert.ok(command.includes('config::save_window_state(&state.base, maximized)'))
  // An unregistered command would fail silently in the frontend.
  const handlers = rust.slice(rust.indexOf('generate_handler!['), rust.indexOf('])', rust.indexOf('generate_handler![')))
  assert.match(handlers, /\bsave_window_state,/)
})

test('the window is built maximized from the saved flag', () => {
  const rust = read('../src-tauri/src/main.rs')
  const setup = rust.slice(rust.indexOf('.setup(|app|'), rust.indexOf('.on_window_event('))
  const reads = setup.indexOf('let maximized = config::saved_maximized(&base);')
  const applies = setup.indexOf('.maximized(maximized)')
  assert.ok(reads >= 0 && applies > reads, 'read before the builder')
  assert.ok(applies < setup.indexOf('.build()'), 'applied before the window exists')
})
