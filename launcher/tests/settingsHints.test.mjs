import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { vendor } from '../src/runtimePlan.ts'

// Vite resolves extensionless local modules.
registerHooks({
  resolve(specifier, context, next) {
    return next(specifier === './controls' ? specifier + '.ts' : specifier, context)
  },
})
const {
  frameCap, generationFactor, outputFor, refreshHint, vramHint, vramTight, TITLE_CAP, TITLE_SIZES,
} = await import('../src/settingsHints.ts')

const MiB = 2 ** 20
const GiB = 2 ** 30
// An RTX 3070 Ti with the unlocker on (its default), DLSS INT8 off, the Series S profile and every setting on Auto,
// before Runtimes has checked the runtimes.
const settings = changes => ({
  frameRate: 'default', generation: 'default', generator: 'default', upscaler: 'default',
  vendor: 'nvidia', gpu: 'NVIDIA GeForce RTX 3070 Ti', unlocker: true, int8: false, runtimes: null,
  console: 'series-s', resolution: 'default', ultrawide: false, ...changes,
})
// What Runtimes found: every frame generation runtime verified, less the ones named.
const installed = (...missing) => Object.fromEntries(['streamline', 'mfg', 'int8', 'fsr', 'xess'].map(id => [id, !missing.includes(id)]))
const display = (refreshHz, maxRefreshHz = refreshHz, width = 2560, height = 1440) =>
  ({ name: 'Test monitor', width, height, refreshHz, maxRefreshHz })
const fit = hint => hint && { factor: hint.factor, fitFactor: hint.fitFactor, fitCap: hint.fitCap, maxRefreshHz: hint.maxRefreshHz }

test('frame generation factor follows the generator, the card and the unlocker', () => {
  for (const [changes, expected] of [
    // RTX 20 and 30 run DLSS frame generation only with the unlocker. Auto falls back to FSR without it.
    [{ generation: '3x', generator: 'dlss', unlocker: false }, 1],
    [{ generation: '3x', unlocker: false }, 2],
    [{ generation: '2x', gpu: 'NVIDIA GeForce RTX 2080 SUPER', unlocker: false }, 2],
    [{ generation: '3x', generator: 'dlss' }, 3],
    [{ generation: '4x' }, 4],
    [{ generation: '4x', gpu: 'NVIDIA GeForce RTX 4090 D', unlocker: false }, 2],
    [{ generation: '4x', gpu: 'NVIDIA GeForce RTX 5070 Ti', unlocker: false }, 4],
    [{ generation: '3x', gpu: 'NVIDIA GeForce RTX 5070 Ti', generator: 'dlss', unlocker: false }, 3],
    [{ generation: '4x', gpu: 'NVIDIA RTX 4000 Ada Generation', unlocker: false }, 2],
    [{ generation: '4x', gpu: 'NVIDIA RTX PRO 6000 Blackwell Workstation Edition', unlocker: false }, 4],
    [{ generation: '2x', gpu: 'NVIDIA RTX A4000', generator: 'dlss', unlocker: false }, 1],
    [{ generation: '2x', gpu: 'Quadro RTX 5000', generator: 'dlss', unlocker: false }, 1],
    // No RTX, no DLSS, unlocker or not.
    [{ generation: '4x', gpu: 'NVIDIA GeForce GTX 1080 Ti', generator: 'dlss' }, 1],
    [{ generation: '4x', gpu: 'NVIDIA GeForce GTX 1080 Ti' }, 2],
    // A card without a name is held to 2×.
    [{ generation: '4x', gpu: null, unlocker: false }, 2],
    [{ generation: '4x', vendor: 'amd', gpu: 'AMD Radeon RX 7900 XTX' }, 2],
    [{ generation: '2x', vendor: 'amd', gpu: 'AMD Radeon RX 7900 XTX', generator: 'dlss' }, 1],
    [{ generation: '4x', generator: 'fsr' }, 2],
    [{ generation: '4x', generator: 'xess' }, 2],
    [{ generation: '3x', generator: 'xess', vendor: 'intel', gpu: 'Intel(R) Arc(TM) B580 Graphics' }, 3],
    // The game's own upscaler (TAAU) gives frame generation no inputs.
    [{ generation: '3x', upscaler: 'off' }, 1],
    [{ generation: 'default' }, 1],
    [{ generation: 'off' }, 1],
    [{ generation: '5x' }, 1],
  ]) assert.equal(generationFactor(settings(changes)), expected, JSON.stringify(changes))
})

test('once Runtimes checked them, the factor follows the frame generation runtimes the game loads', () => {
  const rtx40 = 'NVIDIA GeForce RTX 4090 D'
  const rtx50 = 'NVIDIA GeForce RTX 5070 Ti'
  for (const [changes, expected] of [
    // Everything installed: as before.
    [{ generation: '3x', runtimes: installed() }, 3],
    [{ generation: '4x', generator: 'dlss', runtimes: installed() }, 4],
    [{ generation: '4x', gpu: rtx40, unlocker: false, runtimes: installed() }, 2],
    // DLSS frame generation runs only through Streamline, on every card: Auto falls back to FSR, where its runtime
    // is installed, and a chosen DLSS generator generates nothing.
    [{ generation: '3x', runtimes: installed('streamline') }, 2],
    [{ generation: '3x', runtimes: installed('streamline', 'fsr') }, 1],
    [{ generation: '3x', generator: 'dlss', runtimes: installed('streamline') }, 1],
    [{ generation: '4x', gpu: rtx50, unlocker: false, runtimes: installed('streamline') }, 2],
    [{ generation: '4x', gpu: rtx50, unlocker: false, generator: 'dlss', runtimes: installed('streamline') }, 1],
    // Without the unlocker's DLL the card's own limit applies: none on RTX 30, 2× on RTX 40, 4× on RTX 50.
    [{ generation: '3x', generator: 'dlss', runtimes: installed('mfg') }, 1],
    [{ generation: '3x', runtimes: installed('mfg') }, 2],
    [{ generation: '3x', runtimes: installed('mfg', 'fsr') }, 1],
    [{ generation: '4x', gpu: rtx40, runtimes: installed('mfg') }, 2],
    [{ generation: '4x', gpu: rtx50, generator: 'dlss', runtimes: installed('mfg') }, 4],
    // DLSS INT8 on: its own frame generation replaces the unlocker, which is then not loaded. Without the INT8
    // package neither runs. With DLSS INT8 off its package does not matter.
    [{ generation: '3x', generator: 'dlss', int8: true, runtimes: installed() }, 3],
    [{ generation: '3x', generator: 'dlss', int8: true, runtimes: installed('int8') }, 1],
    [{ generation: '3x', int8: true, runtimes: installed('int8') }, 2],
    [{ generation: '4x', gpu: rtx40, generator: 'dlss', int8: true, runtimes: installed('int8') }, 2],
    [{ generation: '3x', generator: 'dlss', runtimes: installed('int8') }, 3],
    // INT8's frame generation needs the unlocker on, and its DLL too.
    [{ generation: '3x', generator: 'dlss', int8: true, unlocker: false, runtimes: installed() }, 1],
    [{ generation: '3x', generator: 'dlss', int8: true, runtimes: installed('mfg') }, 1],
    // FSR and XeSS generate only with their own runtimes.
    [{ generation: '2x', generator: 'fsr', runtimes: installed('streamline', 'mfg') }, 2],
    [{ generation: '2x', generator: 'fsr', runtimes: installed('fsr') }, 1],
    [{ generation: '2x', generator: 'xess', runtimes: installed('xess') }, 1],
    [{ generation: '3x', generator: 'xess', vendor: 'intel', gpu: 'Intel(R) Arc(TM) B580 Graphics', runtimes: installed() }, 3],
    [{ generation: '3x', generator: 'xess', vendor: 'intel', gpu: 'Intel(R) Arc(TM) B580 Graphics', runtimes: installed('xess') }, 1],
    // Radeon: Auto is FSR.
    [{ generation: '4x', vendor: 'amd', gpu: 'AMD Radeon RX 7900 XTX', runtimes: installed() }, 2],
    [{ generation: '4x', vendor: 'amd', gpu: 'AMD Radeon RX 7900 XTX', runtimes: installed('fsr') }, 1],
  ]) assert.equal(generationFactor(settings(changes)), expected, JSON.stringify(changes))
  // The refresh rate and video memory warnings count what really generates. 3× at Auto's 30 on a 60 Hz monitor:
  // with Streamline 90 FPS, without it FSR's 60, which fits, and without FSR's runtime either nothing.
  assert.equal(refreshHint(settings({ generation: '3x', runtimes: installed() }), display(60)).presented, 90)
  for (const missing of [['streamline'], ['streamline', 'fsr']]) {
    assert.equal(refreshHint(settings({ generation: '3x', runtimes: installed(...missing) }), display(60)), null, missing.join())
  }
  const card = 8017 * MiB
  const ultrawide = display(60, 144, 3440, 1440)
  assert.ok(vramHint(settings({ generation: '3x', ultrawide: true, runtimes: installed('streamline') }), card, ultrawide))
  assert.equal(vramHint(settings({ generation: '3x', ultrawide: true, runtimes: installed('streamline', 'fsr') }), card, ultrawide), null)
  assert.equal(vramHint(settings({ generation: '3x', generator: 'dlss', ultrawide: true, runtimes: installed('streamline') }), card, ultrawide), null)
})

test('Auto keeps the game cap of 30 and other caps the game does not take give no hint', () => {
  assert.equal(TITLE_CAP, 30)
  assert.equal(frameCap('default'), 30)
  for (const cap of ['20', '30', '40', '60']) assert.equal(frameCap(cap), Number(cap))
  for (const value of ['', '0', '50', '120', 'off', '30.5']) assert.equal(frameCap(value), null, value)
})

test('refresh hint compares presented frames with the refresh rate within 1 Hz', () => {
  // 30 × 3 = 90 FPS on a 60 Hz monitor that offers 144 Hz at its size.
  assert.deepEqual(refreshHint(settings({ generation: '3x' }), display(60, 144)), {
    presented: 90, cap: 30, factor: 3, refreshHz: 60, width: 2560, height: 1440,
    fitFactor: 2, fitCap: null, maxRefreshHz: 144,
  })
  // Windows reports 59.94 Hz as 59, and 40 × 3 still fits 119 Hz.
  for (const [changes, hz] of [
    [{ generation: '2x' }, 60], [{ generation: '2x' }, 59], [{ generation: '3x' }, 144],
    [{ generation: '3x', frameRate: '40' }, 119], [{ generation: '4x', frameRate: '60' }, 240],
  ]) assert.equal(refreshHint(settings(changes), display(hz)), null, JSON.stringify(changes) + ' at ' + hz)
  assert.ok(refreshHint(settings({ generation: '2x' }), display(58)))
  // Nothing to compare without frame generation, a refresh rate or a cap the game takes.
  assert.equal(refreshHint(settings({}), display(30)), null)
  assert.equal(refreshHint(settings({ generation: '3x' }), null), null)
  for (const hz of [0, 1]) assert.equal(refreshHint(settings({ generation: '3x' }), display(hz)), null, String(hz))
  assert.equal(refreshHint(settings({ generation: '3x', frameRate: '50' }), display(60)), null)
  assert.equal(refreshHint(settings({ generation: '3x', generator: 'dlss', unlocker: false }), display(60)), null)
})

test('refresh hint suggests the largest factor that fits, else a cap of 30, 40 or 60', () => {
  const hint = (changes, hz, max) => fit(refreshHint(settings(changes), display(hz, max)))
  // 60 × 2 at 60 Hz: no smaller factor, but 30 × 2 fits.
  assert.deepEqual(hint({ generation: '2x', frameRate: '60' }, 60), { factor: 2, fitFactor: null, fitCap: 30, maxRefreshHz: null })
  // 40 × 3 at 60 Hz: 40 × 2 = 80 and 30 × 3 = 90 are still too many, so only turning it off helps.
  assert.deepEqual(hint({ generation: '3x', frameRate: '40' }, 60), { factor: 3, fitFactor: null, fitCap: null, maxRefreshHz: null })
  // FSR stops at 2×: 60 × 2 at 100 Hz fits with a cap of 40.
  assert.deepEqual(hint({ generation: '4x', generator: 'fsr', frameRate: '60' }, 100), { factor: 2, fitFactor: null, fitCap: 40, maxRefreshHz: null })
  // 30 × 4 at 100 Hz: 3× fits.
  assert.deepEqual(hint({ generation: '4x' }, 100), { factor: 4, fitFactor: 3, fitCap: null, maxRefreshHz: null })
  assert.deepEqual(hint({ generation: '4x', frameRate: '20' }, 60), { factor: 4, fitFactor: 3, fitCap: null, maxRefreshHz: null })
  assert.deepEqual(hint({ generation: '4x', frameRate: '60' }, 144), { factor: 4, fitFactor: 2, fitCap: 30, maxRefreshHz: null })
  // A cap of 20 is too slow a base to suggest.
  assert.deepEqual(hint({ generation: '2x' }, 50), { factor: 2, fitFactor: null, fitCap: null, maxRefreshHz: null })
  // A faster mode counts only beyond the tolerance.
  assert.equal(hint({ generation: '3x' }, 60, 61).maxRefreshHz, null)
  assert.equal(hint({ generation: '3x' }, 60, 75).maxRefreshHz, 75)
})

test('output size follows a chosen size, the Ultrawide toggle and the console profile', () => {
  const ultrawide = display(144, 144, 3440, 1440)
  for (const [changes, monitor, expected] of [
    [{}, ultrawide, { width: 1920, height: 1080 }],
    [{ console: 'series-x' }, ultrawide, { width: 3840, height: 2160 }],
    [{ resolution: '2560x1440' }, ultrawide, { width: 2560, height: 1440 }],
    [{ ultrawide: true }, ultrawide, { width: 3440, height: 1440 }],
    [{ ultrawide: true, resolution: '1920x1080' }, ultrawide, { width: 3440, height: 1440 }],
    [{ ultrawide: true, console: 'series-x' }, display(60, 60, 1920, 1080), { width: 1920, height: 1080 }],
    // A size the game does not list starts the patches at that size, whatever the toggle says.
    [{ resolution: '3440x1440' }, null, { width: 3440, height: 1440 }],
    [{ resolution: '2560x1600', ultrawide: true }, ultrawide, { width: 2560, height: 1600 }],
    // Ultrawide needs the monitor's size, within the range auto_res takes.
    [{ ultrawide: true }, null, null],
    [{ ultrawide: true }, display(60, 60, 15360, 4320), { width: 1920, height: 1080 }],
  ]) assert.deepEqual(outputFor(settings(changes), monitor), expected, JSON.stringify(changes))
})

test('the sizes the game lists match larp-game', () => {
  const rust = readFileSync(new URL('../../crates/larp-game/src/settings.rs', import.meta.url), 'utf8')
  const block = rust.match(/pub const TITLE_SIZES: \[\(u32, u32\); \d+\] = \[([^\]]+)\]/)[1]
  assert.deepEqual([...block.matchAll(/\((\d+), (\d+)\)/g)].map(([, w, h]) => w + 'x' + h), [...TITLE_SIZES])
})

test('video memory warning needs under 9 GiB, an output of 3440x1440 or more and frame generation', () => {
  // What Windows reports for an 8 GB RTX 3070 Ti.
  const card = 8017 * MiB
  const ultrawide = display(144, 144, 3440, 1440)
  const fg = settings({ generation: '3x', ultrawide: true })
  assert.equal(vramTight(fg, card, ultrawide), true)
  assert.deepEqual(vramHint(fg, card, ultrawide), { width: 3440, height: 1440, vramBytes: card })
  // Frame generation off: nothing to warn about, but the launcher still does not suggest turning it on.
  const off = settings({ ultrawide: true })
  assert.equal(vramTight(off, card, ultrawide), true)
  assert.equal(vramHint(off, card, ultrawide), null)
  // Enough memory, a smaller output, no reading or an unknown monitor.
  for (const vram of [9 * GiB, 12 * GiB, null, 0]) {
    assert.equal(vramTight(fg, vram, ultrawide), false, String(vram))
    assert.equal(vramHint(fg, vram, ultrawide), null, String(vram))
  }
  assert.equal(vramHint(settings({ generation: '3x', resolution: '2560x1440' }), card, ultrawide), null)
  assert.equal(vramHint(settings({ generation: '3x' }), card, ultrawide), null)
  assert.equal(vramHint(fg, card, null), null)
  // The Series X profile outputs 4K by default.
  assert.deepEqual(vramHint(settings({ generation: '2x', console: 'series-x' }), card, null),
    { width: 3840, height: 2160, vramBytes: card })
  // A DLSS generator that does not run on this card generates no frames to warn about.
  assert.equal(vramHint(settings({ generation: '3x', generator: 'dlss', unlocker: false, ultrawide: true }), card, ultrawide), null)
})

// The launcher's own functions from main.ts, run against fakes.
const main = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true)
function launcher(names, state) {
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  assert.equal(functions.length, names.length)
  runInNewContext(ts.transpileModule(functions.map(node => node.getText(main)).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  return state
}
const format = (key, ...args) => key.replace(/\{(\d+)\}/g, (_, i) => String(args[i]))
const rtx3070 = (monitor = display(60)) => ({ gpu: 'NVIDIA GeForce RTX 3070 Ti', vendorId: 0x10de, vramBytes: 8017 * MiB, display: monitor })
// The rows Runtimes lists: every package verified, less the ones named.
const rows = (...missing) => ['dlss', 'dlss-int8', 'fsr', 'xess', 'streamline', 'mfg']
  .map(id => ({ id, status: missing.includes(id) ? 'Missing' : 'Verified' }))
// The launcher with its default launch options on an 8 GB RTX 3070 Ti, before Runtimes has checked.
const launcherState = changes => ({
  t: format, tx: format, esc: String, icons: { download: '', info: '' }, vendor, refreshHint, vramTight,
  values: {}, pendingSettingWrites: {}, packages: [], runtimesChecked: false, hardware: rtx3070(),
  config: { launch: { useMfgUnlocker: true, dlssInt8: 'off', mfgUnlocker: '', console: 'series-s', resolution: 'default', ultrawide: false } },
  ...changes,
})

test('the hints get the runtimes whose files Runtimes found, once it has checked them', () => {
  const s = launcher(['hintSettings', 'dlssFgStackState', 'settingValue'], launcherState())
  assert.equal(s.hintSettings().runtimes, null)
  assert.equal(s.hintSettings().int8, false)
  // A check that returned no list is no check.
  s.runtimesChecked = true
  assert.equal(s.hintSettings().runtimes, null)
  s.packages = rows()
  assert.deepEqual({ ...s.hintSettings().runtimes }, installed())
  s.packages = rows('streamline', 'dlss-int8')
  assert.deepEqual({ ...s.hintSettings().runtimes }, installed('streamline', 'int8'))
  // The game loads files whose hash does not match (Runtimes offers a repair), so they count.
  s.packages = rows().map(row => ({ ...row, status: 'Installed' }))
  assert.deepEqual({ ...s.hintSettings().runtimes }, installed())
  // Without an absinth.exe, Runtimes lists every package as missing.
  s.packages = rows('dlss', 'dlss-int8', 'fsr', 'xess', 'streamline', 'mfg')
  assert.deepEqual({ ...s.hintSettings().runtimes }, installed('streamline', 'mfg', 'int8', 'fsr', 'xess'))
  // The launcher passes an unlocker file chosen in Advanced in place of the package.
  s.packages = rows('mfg')
  assert.equal(s.hintSettings().runtimes.mfg, false)
  s.config.launch.mfgUnlocker = 'D:\\Tools\\MFGUnlocker.dll'
  assert.equal(s.hintSettings().runtimes.mfg, true)
  s.config.launch.dlssInt8 = 'm-int8'
  assert.equal(s.hintSettings().int8, true)
})

test('presets that turn on 2× frame generation lower the FPS cap to what the display shows, in the same save', () => {
  const apply = (changes = {}, frameRate = '60') => {
    const saves = []
    const s = launcher(['applyBestPreset', 'hintSettings', 'dlssFgStackState', 'settingValue', 'isNvidiaGpu'], launcherState({
      saveConfig: async () => {},
      flushSettingWrites(label) {
        saves.push({ label, ...s.pendingSettingWrites })
        s.pendingSettingWrites = {}
      },
      refreshSettingsViewPreservingFocus() {},
      ...changes,
    }))
    // The unlocker starts off: the preset turns it on, and the cap follows the settings it leaves.
    s.config.launch.useMfgUnlocker = false
    s.values.frame_rate = frameRate
    s.applyBestPreset()
    assert.equal(saves.length, 1)
    return saves[0]
  }
  const dlss = { upscaler: 'dlss', upscaler_mode: 'quality', frame_generation: '2x', frame_generator: 'dlss', reflex: 'on' }
  const fsr = { upscaler: 'fsr', upscaler_mode: 'quality', frame_generation: '2x', frame_generator: 'fsr' }
  const rtxLabel = 'DLSS Quality + DLSS FG 2× + Reflex'
  // 60 × 2 on a 60 Hz monitor: 30 fits.
  assert.deepEqual(apply(), { label: rtxLabel + ' + FPS cap 30', ...dlss, frame_rate: '30' })
  // 60 × 2 at 100 Hz: 40 fits.
  assert.deepEqual(apply({ hardware: rtx3070(display(100)) }), { label: rtxLabel + ' + FPS cap 40', ...dlss, frame_rate: '40' })
  // Frames that fit, no cap of 30 or more that fits, a cap the game does not take, or an unknown monitor: the cap stays.
  for (const [changes, frameRate] of [
    [{ hardware: rtx3070(display(144)) }, '60'], [{}, 'default'], [{ hardware: rtx3070(display(50)) }, '30'],
    [{}, '50'], [{ hardware: rtx3070(null) }, '60'],
  ]) assert.deepEqual(apply(changes, frameRate), { label: rtxLabel, ...dlss }, JSON.stringify(changes) + ' ' + frameRate)
  // Before the hardware is read the launcher offers the FSR setup, and knows no monitor either.
  assert.deepEqual(apply({ hardware: undefined }), { label: 'FSR Quality + FSR FG 2×', ...fsr })
  // Without Streamline the DLSS generator generates nothing, so there is nothing to fit.
  assert.deepEqual(apply({ runtimesChecked: true, packages: rows('streamline') }), { label: rtxLabel, ...dlss })
  // Radeon: FSR 2×, with FSR's runtime installed or not yet checked.
  const radeon = { gpu: 'AMD Radeon RX 7900 XTX', vendorId: 0x1002, vramBytes: 24 * GiB, display: display(60) }
  assert.deepEqual(apply({ hardware: radeon }), { label: 'FSR Quality + FSR FG 2× + FPS cap 30', ...fsr, frame_rate: '30' })
  assert.deepEqual(apply({ hardware: radeon, runtimesChecked: true, packages: rows() }),
    { label: 'FSR Quality + FSR FG 2× + FPS cap 30', ...fsr, frame_rate: '30' })
  assert.deepEqual(apply({ hardware: radeon, runtimesChecked: true, packages: rows('fsr') }), { label: 'FSR Quality + FSR FG 2×', ...fsr })
})

test('the Play page offers no DLSS frame generation install beside the video memory warning', () => {
  const s = launcher(['renderMfgBannerOnPlay', 'fgDiscouraged', 'hintSettings', 'dlssFgStackState', 'settingValue', 'isNvidiaGpu'],
    launcherState({ runtimesChecked: true, packages: rows('streamline', 'mfg'), renderSwitch: () => '<input type="checkbox">' }))
  // 8 GB at 1920×1080: the offer stays.
  assert.match(s.renderMfgBannerOnPlay(), /data-action="install-dlss-fg"/)
  // Ultrawide at 3440×1440: the warning recommends frame generation off, so nothing advertises it.
  s.config.launch.ultrawide = true
  s.hardware = rtx3070(display(60, 144, 3440, 1440))
  assert.equal(s.renderMfgBannerOnPlay(), '')
  // Installed, the bar keeps the unlocker's switch but not the button that turns frame generation on.
  s.packages = rows()
  assert.match(s.renderMfgBannerOnPlay(), /type="checkbox"/)
  assert.doesNotMatch(s.renderMfgBannerOnPlay(), /apply-best-preset/)
  // With enough video memory both offers return.
  s.hardware = { ...s.hardware, vramBytes: 12 * GiB }
  assert.match(s.renderMfgBannerOnPlay(), /data-action="apply-best-preset"/)
  s.packages = rows('streamline')
  assert.match(s.renderMfgBannerOnPlay(), /data-action="install-dlss-fg"/)
})
