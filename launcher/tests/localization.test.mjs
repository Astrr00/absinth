import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import {
  launchFields, dualsenseFields, advancedEngineFields, graphicsTabFields, postfxFields, upscalingTabFields,
  friendlyDescriptions, allowsNative, renderDimensions, parseUpscalerPercent, segmentedTitleControls,
  isBinarySwitchDef, titleSwitchOff, fovSlider, hdrSliderFields,
  advancedGroups, runtimeHighlights, keybindGroups, sprintModeOptions, promptStyleOptions, autoCenterOptions,
  autoPadLayoutControl, pathsReady,
} from '../src/controls.ts'
import { brand, getLanguage, LAUNCHER_LANGUAGES, setLanguage, systemLocale, t } from '../src/i18n.ts'
import { PALETTE_PRESETS } from '../src/palette.ts'
import { ShaderStats } from '../src/shaderStats.ts'

// Resolve the extensionless imports that Vite normally handles.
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
const { esc, renderChoices, renderSwitch } = await import('../src/ui.ts')
const read = file => readFileSync(new URL(file, import.meta.url), 'utf8')
const languages = LAUNCHER_LANGUAGES.map(([code]) => code).filter(code => !['en', 'auto'].includes(code))
globalThis.document = { documentElement: {} }

test('Windows display language, regional aliases and manual overrides', async () => {
  for (const [tag, expected] of [
    ['ar-SA', 'ar'], ['es_MX', 'es'], ['pt-PT', 'pt-BR'], ['zh-SG', 'zh-CN'],
    ['zh-HK', 'zh-TW'], ['zh-Hans-HK', 'zh-CN'], ['zh-Hant', 'zh-TW'], ['xx', 'en'],
  ]) assert.equal(systemLocale([tag]), expected)
  assert.equal(systemLocale(['?', 'ko-KR']), 'ko')
  assert.equal(await setLanguage('auto', 'ar-EG'), 'auto')
  assert.deepEqual(document.documentElement, { lang: 'ar', dir: 'rtl' })
  assert.match(t('Play'), /\p{Script=Arabic}/u)
  assert.match(t('Missing: {0}', 'abc.ini'), /\u2068abc.ini\u2069/)
  await setLanguage('en', 'ar-EG')
  assert.deepEqual(document.documentElement, { lang: 'en', dir: 'ltr' })
  assert.equal(t('Play'), 'Play')
  await Promise.all([setLanguage('fr', null), setLanguage('de', null)])
  assert.equal(getLanguage(), 'de')
  assert.equal(t('toString'), 'toString')
})

test('Game Default labels only the upscaler and preserves the saved off value', () => {
  const button = key => segmentedTitleControls[key].find(option => option.value === 'off')
  assert.equal(button('upscaler').label, 'Game Default (TAAU)')
  assert.equal(button('reflex').label, 'Off')
  assert.equal(renderDimensions('series-s', 'default', 'native', button('upscaler').value, true), '')
})

test('Series S native mode matches supported DLSS output sizes', () => {
  for (const mode of ['dlss', 'default']) {
    for (const size of ['default', '1280x720', '1280x800', '1664x936', '1680x1050', '1920x1080', '1920x1200', '2560x1440']) assert.ok(allowsNative('series-s', size, mode, true))
    for (const size of ['2560x1600', '3440x1440', '3840x2160', '3840x2400', 'unknown']) assert.ok(!allowsNative('series-s', size, mode, true))
  }
  for (const mode of ['fsr', 'xess', 'off']) assert.ok(!allowsNative('series-s', '1280x720', mode, true))
  assert.ok(!allowsNative('series-s', '1280x720', 'default', false))
  assert.ok(allowsNative('series-x', '3840x2160', 'dlss', true))
})

test('DLSS preview follows the output resolution on both profiles', () => {
  for (const profile of ['series-s', 'series-x']) {
    for (const [mode, size] of Object.entries({
      native: '1920×1080', 'ultra quality': '1472×832', quality: '1280×720',
      balanced: '1120×624', performance: '960×544', 'ultra performance': '640×368', default: '960×544',
    })) assert.equal(renderDimensions(profile, '1920x1080', mode, 'dlss', true), size)
  }
  assert.equal(renderDimensions('series-s', '3440x1440', 'balanced', 'dlss', true), '2000×832')
  assert.equal(renderDimensions('series-s', '3440x1440', 'native', 'dlss', true), '2288×960')
  assert.equal(renderDimensions('series-x', '3440x1440', 'native', 'dlss', true), '3440×1440')
  assert.equal(renderDimensions('series-x', '3440x1440', 'performance', 'dlss', true), '1728×720')
  assert.equal(renderDimensions('series-s', '2560x1440', 'balanced', 'dlss', true), '1488×832')
  assert.equal(renderDimensions('series-s', 'default', 'native', 'default', true), '1920×1080')
  assert.equal(renderDimensions('series-s', '2560x1440', 'quality', 'dlss', true), '1712×960')
  assert.equal(renderDimensions('series-s', '3840x2160', 'native', 'dlss', true), '2560×1440')
  assert.equal(renderDimensions('series-x', 'default', 'native', 'dlss', true), '3840×2160')
  assert.equal(renderDimensions('series-s', 'default', 'performance', 'fsr', true), '960×544')
  assert.equal(renderDimensions('series-s', 'default', 'performance', 'off', true), '')
})

test('custom upscaler percentages parse bounds, round to 16px tiles, and clamp Series S above 77%', () => {
  assert.equal(parseUpscalerPercent('32%'), null)
  assert.equal(parseUpscalerPercent('33%'), 33)
  assert.equal(parseUpscalerPercent('42%'), 42)
  assert.equal(parseUpscalerPercent('100%'), 100)
  assert.equal(parseUpscalerPercent('101%'), null)
  assert.equal(parseUpscalerPercent('quality'), null)
  assert.equal(renderDimensions('series-x', '3840x2160', '40%', 'dlss', true), '1536×864')
  assert.equal(renderDimensions('series-x', '3840x2160', '42%', 'dlss', true), '1616×912')
  assert.equal(renderDimensions('series-x', '3440x1440', '40%', 'dlss', true), '1376×576')
  assert.equal(renderDimensions('series-x', '3440x1440', '42%', 'dlss', true), '1440×608')
  assert.equal(renderDimensions('series-x', '3840x2160', '85%', 'dlss', true), '3264×1840')
  assert.equal(renderDimensions('series-s', '3840x2160', '85%', 'dlss', true), '2960×1664')
  assert.equal(renderDimensions('series-s', '3840x2160', '100%', 'dlss', true), '2560×1440')
  assert.equal(renderDimensions('series-s', '1920x1080', '100%', 'dlss', true), '1920×1080')
  assert.equal(renderDimensions('series-s', '1920x1080', '85%', 'fsr', true), '1472×832')
  assert.equal(renderDimensions('series-x', '3840x2160', '32%', 'dlss', true), '')

  // Verify displayChoice matches dlss.rs / F10 fallback: 78..=97 -> 77%, 98..=100 & native -> quality.
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const fn = main.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'displayChoice')
  let saved = 'native'
  let nativeOk = false
  const state = {
    settingValue: () => saved,
    nativeAvailable: () => nativeOk,
    parseUpscalerPercent,
    UPSCALER_SERIES_S_MAX_PERCENT: 77,
  }
  runInNewContext(ts.transpileModule(fn.getText(), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  for (const [value, expected] of [
    ['native', 'quality'], ['100%', 'quality'], ['99%', 'quality'], ['98%', 'quality'],
    ['97%', '77%'], ['85%', '77%'], ['78%', '77%'], ['77%', '77%'], ['42%', '42%'],
  ]) {
    saved = value
    assert.equal(state.displayChoice('upscaler_mode'), expected, value)
  }
  nativeOk = true
  for (const value of ['native', '100%', '85%', '77%']) {
    saved = value
    assert.equal(state.displayChoice('upscaler_mode'), value, 'nativeOk ' + value)
  }
})

test('Graphics exposes only supported anisotropy levels and keeps texture mip bias', async () => {
  const field = launchFields.find(f => f.key === 'anisotropy')
  assert.equal(graphicsTabFields.filter(key => key === field.key).length, 1)
  assert.equal(field.control, 'select')
  assert.deepEqual(field.choices, [['default', 'Default'], ['2', '2×'], ['4', '4×'], ['8', '8×'], ['16', '16×']])
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = ['renderLaunchFieldRow', 'getFieldDimState', 'isLaunchModified', 'handleLaunchInput', 'launchChoiceLabel']
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  const config = { launch: { anisotropy: 'default', mipBias: -0.5 } }
  const state = {
    config, boot: { defaultLaunch: { ...config.launch } }, launchFields, hdrSliderFields, getLanguage,
    t, esc, tx: (...args) => esc(t(...args)), icons: {},
    HTMLInputElement: class {}, isNvidiaGpu: () => false, settingValue: () => 'default',
    setLaunchOptionValue(key, value) { config.launch[key] = value },
  }
  runInNewContext(ts.transpileModule(functions.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    if (code !== 'en') assert.notEqual(t(field.label), field.label, code)
    for (const [value, label] of field.choices) {
      state.handleLaunchInput({ value, reportValidity: () => true }, field.key)
      const html = state.renderLaunchFieldRow(field)
      assert.match(html, /<select [^>]*data-option="anisotropy">/)
      assert.ok(html.includes('LARP_ANISOTROPY'), code)
      assert.ok(html.includes('<option value="' + value + '" selected>' + esc(t(label)) + '</option>'), code)
      assert.deepEqual(state.config.launch, { anisotropy: value, mipBias: -0.5 })
    }
  }
})

test('HDR UI brightness has its own localized selector with Auto (150) and explicit nit values', async () => {
  const key = 'hdr_paper_white'
  const label = 'HDR UI brightness'
  const description = 'Paper white in nits for the separate HUD plane and Absinth overlays in HDR10.'
  const choices = ['80', '100', '120', '150', '180', '203', '250', '300', '350', '400', '450', '500']
  const def = { key, label, description, choices, defaultDetail: '150', launchOnly: false, advanced: false }
  assert.equal(graphicsTabFields.filter(k => k === key).length, 1)
  const hdrIdx = graphicsTabFields.indexOf('hdr')
  assert.deepEqual(graphicsTabFields.slice(hdrIdx + 1, hdrIdx + 1 + hdrSliderFields.length), hdrSliderFields)
  assert.equal(graphicsTabFields[hdrIdx + 1 + hdrSliderFields.length], key)
  const settings = read('../../crates/larp-game/src/settings.rs')
  for (const text of [key, label, description]) assert.ok(settings.includes(JSON.stringify(text)), text)

  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = ['renderTitleSettingRow', 'getFieldDimState', 'displayChoice', 'isTitleModified', 'settingValue', 'formatChoiceLabel', 'formatSliderReadout']
  const declarations = main.statements.filter(node =>
    (ts.isVariableStatement(node) && node.declarationList.declarations.some(d => d.name.getText() === 'TITLE_CASE')) ||
    (ts.isFunctionDeclaration(node) && names.includes(node.name?.text)))
  const state = {
    config: { launch: {} }, values: { hdr: 'off' }, pendingSettingWrites: {}, isNvidiaGpu: () => false,
    friendlyDescriptions, segmentedTitleControls, titleSwitchOff, isBinarySwitchDef, hdrSliderFields, fovSlider,
    definitions: new Map([
      ['hdr_peak_brightness', { key: 'hdr_peak_brightness', label: 'HDR peak brightness', description: '', choices: ['400', '1000', '4000'], launchOnly: false, advanced: false }],
      ['hdr_black_level', { key: 'hdr_black_level', label: 'HDR black level', description: '', choices: ['0', '50', '100'], launchOnly: false, advanced: false }],
      ['hdr_brightness', { key: 'hdr_brightness', label: 'HDR brightness', description: '', choices: ['0', '50', '100'], launchOnly: false, advanced: false }],
    ]),
    icons: {},
    t, esc, tx: (...args) => esc(t(...args)),
  }
  runInNewContext(ts.transpileModule(declarations.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    if (code !== 'en') {
      assert.notEqual(t(label), label, code)
      assert.notEqual(t(description), description, code)
    }
    for (const selected of ['default', '150', '203', '500']) {
      state.values[key] = selected
      const html = state.renderTitleSettingRow(def)
      assert.ok(html.includes(esc(t(label))) && html.includes(esc(t(description))), code)
      assert.match(html, /<select [^>]*data-setting="hdr_paper_white">/)
      const options = [...html.matchAll(/<option value="([^"]+)"( selected)?>([^<]*)<\/option>/g)]
      assert.deepEqual(options.map(([, value]) => value), ['default', ...choices], code)
      assert.equal(options[0][3], esc(t('Auto ({0})', '150')), code)
      assert.deepEqual(options.filter(option => option[2]).map(option => option[1]), [selected], code)
      assert.equal(state.values.hdr, 'off')
    }
    // PR #1287 HDR calibration sliders dim when HDR10 is off and enable with localized units when on.
    const peakDef = state.definitions.get('hdr_peak_brightness')
    state.values.hdr = 'off'
    state.values.hdr_peak_brightness = '1000'
    const dimmed = state.renderTitleSettingRow(peakDef)
    assert.ok(dimmed.includes('is-dimmed'), code)
    assert.ok(dimmed.includes(esc(t('Turn on HDR10 above to adjust this.'))), code)
    assert.match(dimmed, /<input type="range"[^>]*data-slider="hdr_peak_brightness"[^>]* disabled>/, code)
    state.values.hdr = 'on'
    const active = state.renderTitleSettingRow(peakDef)
    assert.ok(!active.includes('is-dimmed'), code)
    assert.ok(active.includes(esc(t('Set this to the peak brightness of your display.'))), code)
    assert.ok(active.includes(esc(t('{0} nits', '1000'))), code)
    state.values.hdr = 'off'
  }
})

test('PlayStation input uses one localized select and preserves effects while SDL is selected', async () => {
  const [input, ...effects] = dualsenseFields
  assert.equal(input, 'dsInput')
  assert.deepEqual(effects, ['dsTriggers', 'dsTriggerStrength', 'dsLightbar', 'dsHaptics'])
  const field = key => launchFields.find(f => f.key === key)
  assert.equal(field(input).control, 'select')
  assert.deepEqual(field(input).choices.map(([id]) => id), ['auto', 'native', 'sdl'])
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = ['renderLaunchFieldRow', 'getFieldDimState', 'launchChoiceLabel', 'isLaunchModified',
    'handleLaunchInput', 'setLaunchOptionValue']
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  const prefs = { dsTriggers: true, dsTriggerStrength: 'weak', dsLightbar: 'amber', dsHaptics: false }
  const config = { launch: { dsInput: 'auto', ...prefs } }
  const sdl = { id: 'sdl', missing: [], mismatched: [] }
  let notice
  const state = {
    config, boot: { defaultLaunch: { ...config.launch } }, launchFields, dualsenseFields, hdrSliderFields,
    optionRangeSaveTimer: undefined, window: { clearTimeout() {} },
    getLanguage, t, esc, tx: (...args) => esc(t(...args)), icons: {}, renderSwitch,
    HTMLInputElement: class {}, isNvidiaGpu: () => false, settingValue: () => 'default',
    packages: [sdl], runtimesChecked: true, refreshSettingsViewPreservingFocus() {},
    saveConfig: async text => { notice = text },
  }
  runInNewContext(ts.transpileModule(functions.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  const render = key => state.renderLaunchFieldRow(field(key))
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    const labels = [t('Auto'), code === 'en' ? 'Native' : t('Native input'), 'SDL']
    assert.equal(new Set(labels).size, 3, code)
    for (const [value, label] of [['sdl', labels[2]], ['native', labels[1]], ['auto', labels[0]]]) {
      state.handleLaunchInput({ value, reportValidity: () => true }, input)
      assert.equal(notice, t('PlayStation input') + ': ' + label, code)
      assert.deepEqual(config.launch, { dsInput: value, ...prefs })
      const html = render(input)
      assert.match(html, /<select [^>]*data-option="dsInput">/)
      assert.ok(html.includes('<option value="' + value + '" selected>' + esc(label) + '</option>'), code)
      for (const key of effects) {
        const row = render(key)
        assert.equal(/<(?:select|input)\b[^>]* disabled>/.test(row), value === 'sdl' && key !== 'dsHaptics', code + ' ' + key)
        assert.equal(/<button\b[^>]* disabled>/.test(row), value === 'sdl' && key !== 'dsHaptics', code + ' ' + key)
      }
      if (value !== 'sdl') continue
      assert.ok(html.includes('SDL3.dll') && html.includes('USB'), code)
      for (const checked of [true, false]) {
        const target = Object.assign(new state.HTMLInputElement(), { type: 'checkbox', checked, reportValidity: () => true })
        state.handleLaunchInput(target, 'dsHaptics')
        assert.deepEqual(config.launch, { dsInput: 'sdl', ...prefs, dsHaptics: checked })
      }
      const warning = esc(t('Check SDL3.dll in Runtimes or in your custom SDL folder.'))
      assert.ok(!html.includes(warning))
      sdl.missing = ['sdl3-license.txt']
      assert.ok(!render(input).includes(warning))
      for (const property of ['missing', 'mismatched']) {
        sdl[property] = ['SDL3.dll']
        assert.ok(render(input).includes(warning), code)
        sdl[property] = []
      }
    }
  }
})

test('Graphics offers display sync as one localized choice shared with F10', async () => {
  assert.equal(graphicsTabFields.filter(key => key === 'display_sync').length, 1)
  assert.ok(!launchFields.some(field => ['allowTearing', 'vsync'].includes(field.key)))
  for (const code of languages) {
    const catalog = (await import('../src/locales/' + code + '.ts')).default
    const choices = ['No tearing', 'VRR (FreeSync / G-SYNC)', 'VSync', 'Allow tearing']
    assert.equal(new Set(choices.map(label => catalog[label])).size, choices.length, code)
    assert.ok(catalog[friendlyDescriptions.display_sync].includes('FreeSync'), code)
    assert.ok(catalog[friendlyDescriptions.display_sync].includes('G-SYNC'), code)
  }
})

test('Graphics post-FX includes lens flares and Upscaling exposes opt-in DLSS-G HUD recomposition', async () => {
  assert.equal(postfxFields.filter(key => key === 'lens_flares').length, 1)
  assert.equal(upscalingTabFields.filter(key => key === 'frameGenerationUi').length, 1)
  const uiField = launchFields.find(f => f.key === 'frameGenerationUi')
  assert.equal(uiField.control, 'toggle')
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const fn = main.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'getFieldDimState')
  let nvidia = true
  const values = { frame_generation: 'default', frame_generator: 'default', upscaler: 'dlss' }
  const state = {
    config: { launch: { autoMipBias: false, dsInput: 'auto' } },
    hdrSliderFields,
    t, isNvidiaGpu: () => nvidia, settingValue: k => values[k] ?? 'default',
  }
  runInNewContext(ts.transpileModule(fn.getText(), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  await setLanguage('en', null)
  assert.equal(state.getFieldDimState('frameGenerationUi').disabled, true)
  values.frame_generation = '2x'
  assert.equal(state.getFieldDimState('frameGenerationUi').disabled, false)
  values.frame_generator = 'fsr'
  assert.equal(state.getFieldDimState('frameGenerationUi').disabled, true)
  values.frame_generator = 'dlss'
  nvidia = false
  assert.equal(state.getFieldDimState('frameGenerationUi').disabled, true)
  for (const code of languages) {
    const catalog = (await import('../src/locales/' + code + '.ts')).default
    assert.ok(catalog['Lens flares']?.trim(), code)
    assert.ok(catalog[friendlyDescriptions.lens_flares]?.includes('1.0.2.1'), code)
    assert.ok(catalog[uiField.label]?.includes('DLSS-G'), code)
  }
})

test('Graphics groups the F9 size with its switch and translates both the label and hint', async () => {
  assert.equal(graphicsTabFields.filter(key => key === 'panel_scale').length, 1)
  assert.equal(graphicsTabFields[graphicsTabFields.indexOf('perfOverlay') + 1], 'panel_scale')
  for (const code of languages) {
    const catalog = (await import('../src/locales/' + code + '.ts')).default
    assert.ok(catalog['Performance overlay size'], code)
    assert.ok(catalog[friendlyDescriptions.panel_scale]?.includes('F9'), code)
  }
})

test('the Play page keeps preparation results and cancellation available while the data folder needs setup', () => {
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const render = main.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'renderPlay')
  const state = {
    tx: esc, icons: {}, renderFactsBarInner: () => '', renderFirstRunSetup: () => 'SETUP',
    renderQuickGraphicsInner: () => 'QUICK', renderSwitch, renderPlayStatusStripInner: () => '',
    renderCoopPlayBanner: () => '', renderSessionHistoryCard: () => '', sessionHistoryViewState: () => ({}),
    renderVramCardInner: () => '', config: { launch: { playAfterShaders: false } },
    coopLocalIp: null, starting: false, stopping: false, runtimeBusy: false, updateInstalling: false, process: undefined,
  }
  runInNewContext(ts.transpileModule(render.getText(), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  const ok = { state: 'ok' }
  for (const dataDir of [{ state: 'missing' }, ok]) {
    const paths = { gameDir: ok, larpExe: ok, cacheDir: ok, dataDir }
    assert.equal(pathsReady('shaders', paths), true)
    state.ready = pathsReady('play', paths)
    const html = state.renderPlay()
    assert.equal(html.includes('SETUP'), !state.ready)
    assert.equal(html.includes('QUICK'), state.ready)
    for (const id of ['shader-result', 'shader-drawer', 'shader-compile-limit', 'shader-cancel']) {
      assert.equal(html.split(`id="${id}"`).length, 2, id)
    }
  }
})

test('the Prepare drawer localizes memory limits separately from progress and clears them between runs', async () => {
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = ['resetLiveMetrics', 'ingestLogMetrics', 'updateShaderDrawer']
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  const notice = {}, progress = {}, percent = {}
  const elements = { 'shader-drawer': {}, 'shader-compile-limit': notice, 'shader-msg': progress, 'shader-pct': percent }
  const state = { process: { active: true, kind: 'shaders' }, ShaderStats, el: id => elements[id], t, getLanguage }
  runInNewContext(ts.transpileModule(functions.map(fn => fn.getText(main)).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  state.resetLiveMetrics('shaders')
  const log = text => state.ingestLogMetrics({ source: 'stdout', text })
  log('PROGRESS 2/5')
  for (const code of languages) {
    await setLanguage(code, null)
    log('COMPILE_LIMIT commit 2')
    assert.equal(notice.hidden, false)
    assert.equal(notice.textContent, t('Windows is near its commit limit. Worker limit reduced to {0}.', 2), code)
    log('COMPILE_LIMIT ram 1')
    assert.equal(notice.textContent, t('Available RAM is low. Worker limit reduced to {0}.', 1), code)
    assert.equal(progress.textContent, t('Translating shaders · {0} / {1}', '2', '5'), code)
    assert.equal(percent.textContent, '40%')
    log('COMPILE_LIMIT none 0')
    assert.equal(notice.hidden, true)
    assert.equal(notice.textContent, '')
  }
  log('COMPILE_LIMIT ram 2')
  state.process.active = false
  state.updateShaderDrawer()
  assert.equal(notice.textContent, '')
  state.resetLiveMetrics('shaders')
  state.process.active = true
  state.updateShaderDrawer()
  assert.equal(notice.hidden, true)
  await setLanguage('en', null)
})

test('shader preparation modes are available in Advanced and use translated labels', async () => {
  const field = launchFields.find(field => field.key === 'prepareMode')
  assert.equal(field.control, 'select')
  assert.deepEqual(field.choices.map(([value]) => value), ['full', 'balanced', 'fast'])
  assert.equal(advancedEngineFields.filter(key => key === field.key).length, 1)
  for (const code of languages) {
    const catalog = (await import('../src/locales/' + code + '.ts')).default
    const labels = field.choices.map(([, label]) => catalog[label])
    assert.ok(labels.every(label => label?.trim()), code)
    assert.equal(new Set(labels).size, 3, code)
    assert.ok(catalog['Balanced requires a newer vodka.exe. Update or choose Fast or Full.']?.includes('vodka.exe'), code)
  }
})

test('environment variable problems name the line and variable in every language', async () => {
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = ['customEnvMessage', 'renderCustomEnvErrors', 'renderCustomEnvSection']
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  assert.equal(functions.length, names.length)
  const { parseCustomEnv } = await import('../src/customEnv.ts')
  const state = {
    t, esc, tx: (...args) => esc(t(...args)), parseCustomEnv,
    customEnvDraft: undefined, customEnvChecked: false, config: { launch: { customEnv: ['# saved', 'DXVK_HUD=fps'] } },
  }
  runInNewContext(ts.transpileModule(functions.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  const problems = [
    { line: 17, code: 'format', key: '' },
    { line: 23, code: 'name', key: '1ST' },
    { line: 31, code: 'reserved', key: 'NO_COLOR' },
    { line: 37, code: 'path', key: 'LARP_DATA_DIR' },
    { line: 42, code: 'duplicate', key: 'DXVK_HUD' },
  ]
  const help = "One KEY=VALUE per line. Lines starting with # are ignored. Applies to Play and Prepare Shaders. Values here override the launcher's own settings, so a wrong value can stop the game from starting."
  await setLanguage('en', null)
  const english = problems.map(problem => state.customEnvMessage(problem))
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    const messages = problems.map(problem => state.customEnvMessage(problem))
    assert.equal(new Set(messages).size, problems.length, code)
    messages.forEach((message, i) => {
      assert.ok(message.includes(String(problems[i].line)) && message.includes(problems[i].key), code + ' ' + message)
      if (code !== 'en') assert.notEqual(message, english[i], code)
    })
    // KEY=VALUE, # and _ are syntax, so they stay as typed in every language.
    assert.ok(messages[0].includes('KEY=VALUE') && messages[1].includes('_'), code)
    assert.ok(t(help).includes('KEY=VALUE') && t(help).includes('#'), code)
    state.customEnvDraft = undefined
    state.customEnvChecked = false
    const saved = state.renderCustomEnvSection(false)
    assert.ok(saved.includes('>\n# saved\nDXVK_HUD=fps</textarea>'), code)
    assert.ok(saved.includes(esc(t(help))) && !saved.includes('aria-invalid'), code)
    // A rejected draft survives redraws together with its translated problems.
    state.customEnvDraft = 'DXVK_HUD=fps\nno_color=0\nlarp_cache_dir=D:\\Cache'
    state.customEnvChecked = true
    const draft = state.renderCustomEnvSection(true)
    assert.ok(draft.includes('id="custom-env-section" hidden'), code)
    assert.ok(draft.includes('>\nDXVK_HUD=fps\nno_color=0\nlarp_cache_dir=D:\\Cache</textarea>') && draft.includes('aria-invalid="true"'), code)
    assert.ok(draft.includes('<li>' + esc(state.customEnvMessage({ line: 2, code: 'reserved', key: 'no_color' })) + '</li>'), code)
    assert.ok(draft.includes('<li>' + esc(state.customEnvMessage({ line: 3, code: 'path', key: 'larp_cache_dir' })) + '</li>'), code)
  }
  await setLanguage('en', null)
})

test('segmented controls translate visible labels without changing stored values', async () => {
  const groups = [
    ...Object.entries(segmentedTitleControls).map(([key, options]) => ['setting', key, options]),
    ...launchFields.filter(f => f.control === 'segmented').map(f =>
      ['option', f.key, f.choices.map(([value, label]) => ({ value, label }))]),
    ['kb-prompts', 'prompts', promptStyleOptions],
    ['kb-autocenter', 'vehicleAutoCenter', autoCenterOptions],
    ['kb-sprint', 'sprintMode', sprintModeOptions],
  ]
  for (const code of languages) {
    await setLanguage(code, null)
    const catalog = (await import('../src/locales/' + code + '.ts')).default
    for (const [kind, key, options] of groups) {
      const html = renderChoices(kind, key, key, options[0].value, options)
      const attr = kind.startsWith('kb-') ? kind : 'seg-value'
      for (const { value, label } of options) {
        assert.ok(html.includes('data-' + attr + '="' + esc(value) + '"'), code + ' ' + key + ' ' + value)
        assert.ok(html.includes('>' + esc(catalog[label] ?? label) + '</button>'), code + ' ' + key + ' ' + label)
      }
    }
  }
})

test('auto-soft keeps the manual launcher bias visible and inactive without changing the title setting', async () => {
  const auto = launchFields.find(f => f.key === 'autoMipBias')
  const manual = launchFields.find(f => f.key === 'mipBias')
  assert.equal(auto.control, 'toggle')
  assert.equal(manual.placeholder, 'Default')
  assert.equal(advancedEngineFields.filter(key => key === auto.key).length, 1)
  assert.equal(advancedEngineFields[advancedEngineFields.indexOf(auto.key) + 1], manual.key)
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = ['renderLaunchFieldRow', 'getFieldDimState', 'isLaunchModified', 'handleLaunchInput', 'launchChoiceLabel']
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  const config = { launch: { autoMipBias: false, mipBias: -0.5 } }
  const state = {
    config, boot: { defaultLaunch: { ...config.launch } }, launchFields, hdrSliderFields, getLanguage, renderSwitch,
    t, esc, tx: (...args) => esc(t(...args)), icons: {},
    HTMLInputElement: class {}, isNvidiaGpu: () => false, settingValue: () => 'default',
    setLaunchOptionValue(key, value) { config.launch[key] = value },
  }
  runInNewContext(ts.transpileModule(functions.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  const toggle = Object.assign(new state.HTMLInputElement(), { type: 'checkbox', reportValidity: () => true })
  const number = Object.assign(new state.HTMLInputElement(), { type: 'number', value: '', reportValidity: () => true })
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    if (code !== 'en') assert.notEqual(t(auto.description), auto.description, code)
    assert.ok(state.renderLaunchFieldRow(auto).includes('auto-soft'), code)
    for (const checked of [true, false]) {
      toggle.checked = checked
      state.handleLaunchInput(toggle, auto.key)
      const row = state.renderLaunchFieldRow(manual)
      assert.match(row, /data-option="mipBias"\s+value="-0\.5"/)
      assert.equal(/<input\b[^>]* disabled>/.test(row), checked, code)
      assert.equal(/<button\b[^>]* disabled>/.test(row), checked, code)
      assert.equal(state.getFieldDimState('manual_mip_bias').disabled, false)
      if (checked) state.handleLaunchInput(number, manual.key)
      assert.deepEqual(state.config.launch, { autoMipBias: checked, mipBias: -0.5 })
    }
  }
  state.handleLaunchInput(number, manual.key)
  assert.equal(state.config.launch.mipBias, null)
})

test('DLSS choices preserve model letters, precision and sparsity in every language', async () => {
  const technical = label => (label.match(/(?<!\p{L})(?:[A-Z]|FP16|INT8|2:4)(?!\p{L})/gu) ?? []).sort()
  for (const code of languages) {
    await setLanguage(code, null)
    for (const key of ['dlssInt8', 'dlssPreset']) {
      const { choices } = launchFields.find(field => field.key === key)
      for (const [, label] of choices) assert.deepEqual(technical(t(label)), technical(label), code + ' ' + label)
    }
  }
})

// Run just the launcher's formatter with an identity translator. This gives us
// the exact catalog keys used in save notices and search, including numeric
// prefixes such as "1 level down", without booting the launcher.
function titleChoiceLabels(main, settings) {
  const declarations = main.statements.filter(node =>
    (ts.isVariableStatement(node) && node.declarationList.declarations.some(d => d.name.getText() === 'TITLE_CASE')) ||
    (ts.isFunctionDeclaration(node) && node.name?.text === 'formatChoiceLabel'))
  const source = declarations.map(node => node.getText()).join('\n') + '\nformatChoiceLabel'
  const format = runInNewContext(ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, { t: text => text })
  return [...settings.matchAll(/\bc\(\s*"([^"]+)",/g)].map(([, value]) => format(value))
}

function requiredMessages() {
  const required = new Set([...advancedGroups, ...Object.values(runtimeHighlights)])
  const stats = new ShaderStats()
  required.add(stats.label)
  stats.compatibility = true
  required.add(stats.label)
  for (const { actions } of keybindGroups) for (const { pad } of actions) required.add(pad)
  for (const { name } of PALETTE_PRESETS) required.add(name)
  for (const { key, choices } of launchFields) {
    for (const [value, label] of choices ?? []) {
      // Language names are autonyms. Only the system default is localized.
      if (key !== 'gameLanguage' || value === 'auto') required.add(label)
    }
  }
  const settings = read('../../crates/larp-game/src/settings.rs')
  for (const file of ['main', 'controls', 'ui', 'palette', 'backend-text', 'mods', 'achievements', 'photos', 'coop', 'sessionHistory', 'crashAnalyzer', 'graphicsProfiles', 'shaderStats']) {
    const root = ts.createSourceFile(file + '.ts', read('../src/' + file + '.ts'), ts.ScriptTarget.Latest, true)
    if (file === 'main') for (const label of titleChoiceLabels(root, settings)) required.add(label)
    function scan(node) {
      if (ts.isStringLiteralLike(node)) {
        const p = node.parent
        const call = ts.isCallExpression(p) && (
          (['t', 'tx', 'backendText'].includes(p.expression.getText()) && p.arguments[0] === node) ||
          (['renderSwitch', 'renderChoices'].includes(p.expression.getText()) && p.arguments[2] === node) ||
          (p.expression.getText() === 'renderBindingSwitch' && p.arguments.indexOf(node) > 0)
        )
        // Status fields reach backendText later, including conditional path details.
        const expr = ts.isConditionalExpression(p) && p.condition !== node ? p : node
        const prop = expr.parent
        const field = ts.isPropertyAssignment(prop) && prop.initializer === expr &&
          (/^(label|shortLabel|help|description|placeholder|title|offHint|tagline|message|detail)$/.test(prop.name.getText()) ||
            ['TITLE_CASE', 'friendlyDescriptions'].includes(prop.parent.parent.name?.getText()))
        const pathError = ts.isBinaryExpression(p) && p.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken &&
          p.right === node && ts.isPropertyAccessExpression(p.left) && p.left.name.text === 'reason'
        if (call || field || pathError || (file === 'backend-text' && ts.isArrayLiteralExpression(p))) required.add(node.text)
      }
      ts.forEachChild(node, scan)
    }
    scan(root)
  }
  for (const match of settings.matchAll(/(?:label: |untested\("[^"]+", )"([^"]+)"/g)) required.add(match[1])
  const filterValidation = 'Choose Default, 2×, 4×, 8× or 16× for anisotropic filtering.'
  assert.ok(read('../src-tauri/src/config.rs').includes(JSON.stringify(filterValidation)))
  required.add(filterValidation)
  for (const match of read('../src-tauri/src/runtimes.rs').matchAll(/detail: "([^"]+)"/g)) required.add(match[1])
  // Native diagnostics and status messages that reach the UI without a frontend literal.
  const nativeSources = ['main', 'process', 'runtimes', 'pcsetup', 'save_import']
    .map(name => read('../src-tauri/src/' + name + '.rs')).join('\n')
  for (const message of [
    "The driver's shader heap is raised for vodka.exe (fewer 0x887A0005 device resets).",
    "Missing shader-replace folder next to vodka.exe. Extract the full vodka-win64.zip archive (including shader-replace) into one folder.",
    "Downloading official archive",
    "Verifying archive files",
    "Installing verified files",
    "Another launcher operation is in progress",
    "Stop the current operation before importing saves.",
    "Choose a save folder separate from the current VODKA saves.",
    "Backup already exists. Please retry the import.",
    "AMD shader compiler crashed (0xC0000005). Update your Radeon driver. If it happens again, share launcher.log.",
    "Crash (0xC0000005 in AMD shader compiler): Update your AMD Radeon driver, try Series S, and share launcher.log if the crash repeats.",
    "Display refresh rate",
    "Open display settings",
    "Set to turn off after restart: DLSS Frame Generation cannot run without it.",
    "Turned on; restart Windows for it to take effect.",
    "MSI Afterburner is running without RivaTuner, so no overlay hooks the game. If you see GPU crashes, try resetting any GPU overclock.",
  ]) {
    assert.ok(nativeSources.includes(JSON.stringify(message)), 'Native message changed: ' + message)
    required.add(message)
  }
  const processSource = read('../src-tauri/src/process.rs')
  for (const [, message] of processSource.matchAll(/output\.message\("([^"]+)"\)/g)) required.add(message)
  // Completion notices also arrive over IPC, assembled from the process kind.
  const completion = processSource.match(/let message = if active\.cancelled\b(.*?)output\.note\(&message\)/s)[1]
  for (const [, message] of completion.matchAll(/"([^"]+)"\.into\(\)/g)) required.add(message)
  const finished = completion.match(/format!\("([^"]+)", kind\.label\(\)\)/)[1]
  const kindLabels = processSource.match(/fn label\(self\).*?match self \{([^}]+)}/s)[1]
  for (const [, label] of kindLabels.matchAll(/Self::\w+ => "([^"]+)"/g)) required.add(finished.replace('{}', label))
  const brands = /^(?:Xbox|PlayStation|DLSS|XeSS|FSR|RCAS|CAS|NVIDIA Reflex|VODKA|HDR10|Series [XS]|USB|LS\+RS|[LR][SBT]|[A-Z]|MB|GB|MiB|GiB|vodka\.exe)$/
  return [...required].filter(key => /[a-z]/i.test(key) && !brands.test(key))
}

test('startup recovery renders localized notices and opens only the relevant destination', async () => {
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = [
    'refineFailureNotice', 'setNotice', 'renderNotice', 'runAction', 'selectTab', 'refreshRuntimes',
    'pickPath', 'wireEvents', 'createLogRowElement', 'formatPlainLog',
  ]
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  const calls = []
  const canvas = { scrollTop: 800 }
  let reveals = 0
  const host = {
    classList: { toggle() {} },
    scrollIntoView({ block }) { assert.equal(block, 'nearest'); reveals++; canvas.scrollTop = 0 },
  }
  const handlers = {}, capture = {}
  class Element {
    closest(selector) {
      if (selector === 'button' || selector.includes('#notice button')) return this.button
      return null
    }
  }
  const state = {
    Element, capturedButton: null, drawSettingsTabContent() {}, settingsTab: "keybinds", refreshSetup() {},
    app: { addEventListener(type, handler) { handlers[type] = handler } },
    document: {
      addEventListener(type, handler) { capture[type] = handler },
      createElement() { return { dataset: {}, append(...children) { this.children = children } } },
    },
    window: { addEventListener() {}, setInterval() {} },
    mouseButtonToToken: () => 'Mouse1', domKeyToToken: event => event.key,
    commitCapturedKey: token => calls.push(['binding', token]),
    t, esc, backendText, tx: (...args) => esc(t(...args)), icons: {}, notice: undefined,
    setupChecks: [{ fix: true }], isBulkSetupFix: () => true,
    config: { paths: { gameDir: 'F:/old', larpExe: 'F:/vodka.exe' } },
    pathFields: [{ key: 'gameDir', label: 'Game Folder' }], updateInstalling: false, updateRevision: 0,
    tab: 'Play', capturingBind: {}, runtimeBusy: false, runtimeRequest: 0, renderPane() {},
    el(id) {
      if (id === 'notice') return host
      if (id === 'canvas') return canvas
      if (id === 'package-agility') return { scrollIntoView: () => calls.push(id) }
      if (id.startsWith('tab-')) return { focus: () => calls.push(id) }
    },
    async invoke(command) { calls.push(command); return [] },
    async open(options) {
      assert.equal(options.directory, true)
      assert.equal(options.defaultPath, 'F:/old')
      calls.push('picker')
      return state.selection
    },
    async changePath(key, path) { calls.push([key, path]) },
  }
  runInNewContext(ts.transpileModule(functions.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  const show = startupError => {
    const { text, actions } = state.refineFailureNotice({ startupError, message: 'original diagnostic' })
    state.setNotice(text, true, actions)
    assert.equal(actions.length, 2)
    assert.equal(actions[0].primary, true)
    assert.equal(actions[1].action, 'open-logs')
    assert.notEqual(backendText(text), text)
    assert.ok(host.innerHTML.includes(esc(backendText(text))))
    for (const { label } of actions) assert.ok(host.innerHTML.includes(esc(t(label))))
    return host.innerHTML.match(/class="btn sm primary" data-action="([^"]+)"/)[1]
  }
  for (const code of languages) {
    await setLanguage(code, null)
    assert.equal(show('agility'), 'notice-open-runtimes')
    assert.match(host.innerHTML, /0x887E0003/)
    assert.notEqual(t('Open Runtimes'), 'Open Runtimes')
    assert.equal(show('gameBuild'), 'notice-pick-game')
    assert.match(host.innerHTML, /game_scarlett_master\.exe/)
    const incomplete = { kind: 'shaders', message: 'Shader preparation incomplete', startupError: null }
    const empty = state.refineFailureNotice({ ...incomplete, total: 0 })
    state.setNotice(empty.text, true, empty.actions)
    assert.ok(host.innerHTML.includes(esc(t(incomplete.message))))
    assert.equal(empty.actions[0].action, 'notice-pick-game')
    assert.equal(empty.actions[1].action, 'open-logs')
    const skipped = state.refineFailureNotice({ ...incomplete, total: 2 })
    assert.equal(skipped.actions.length, 1)
    assert.equal(skipped.actions[0].action, 'open-logs')
  }
  assert.deepEqual(calls, [])
  const init = 'VODKA could not initialize Direct3D 12 ({0}). See launcher.log for details.'
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    for (const [startupError, expected, hex] of [
      [{ d3d12: 0x8007000E }, init, '0x8007000E'],
      [{ d3d12: 0x887A0004 }, init, '0x887A0004'],
      ['enhancedBarriers', 'VODKA requires Direct3D 12 enhanced barriers, which are unavailable on the selected GPU (0x887A0004).', '0x887A0004'],
    ]) {
      const { text, actions } = state.refineFailureNotice({ kind: 'play', startupError, message: 'Play ended with exit code 1' })
      const localized = t(expected, hex)
      if (code !== 'en') assert.notEqual(localized, expected.replace('{0}', hex))
      assert.ok(localized.includes(hex))
      assert.equal(actions.length, 1)
      assert.equal(actions[0].action, 'open-logs')
      assert.equal(actions[0].primary, true)
      canvas.scrollTop = 800
      state.setNotice(text, true, actions)
      assert.equal(canvas.scrollTop, 0)
      assert.ok(host.innerHTML.includes(esc(localized)))
      assert.ok(host.innerHTML.includes(esc(t('Open Logs Folder'))))
      await state.runAction(actions[0].action)
      assert.deepEqual(calls.splice(0), ['open_logs'])
    }
  }
  const line = { source: 'stderr', timestamp: '12:00', text: 'Error: VODKA could not initialize Direct3D 12 (0x8007000E).' }
  assert.equal(state.createLogRowElement(line).children[2].textContent, line.text)
  assert.equal(state.formatPlainLog(line), '[12:00] [stderr] ' + line.text + '\n')
  state.wireEvents()
  for (const key of [null, 'Enter', ' ']) {
    for (const failure of ['agility', 'gameBuild']) {
      state.tab = 'Settings'
      state.capturingBind = { action: 'jump', index: 0 }
      canvas.scrollTop = 800
      const previous = reveals
      const action = show(failure)
      assert.equal(canvas.scrollTop, 0)
      const before = state.notice
      canvas.scrollTop = 120
      show(failure)
      state.renderNotice()
      assert.equal(reveals, previous + 1)
      assert.equal(canvas.scrollTop, 120)
      assert.deepEqual(calls, [])
      const button = Object.assign(new Element(), { dataset: { action } })
      button.button = button
      const target = key ? button : Object.assign(new Element(), { button }) // nested label
      const event = {
        target, button: 0, detail: key ? 0 : 1, key,
        preventDefault: () => assert.fail('blocked notice action'),
        stopPropagation: () => assert.fail('swallowed notice action'),
      }
      capture[key ? 'keydown' : 'mousedown'](event)
      capture.click(event)
      await handlers.click(event)
      assert.equal(state.capturingBind, null)
      assert.equal(state.notice, before)
      if (failure === 'agility') {
        assert.equal(state.tab, 'Runtimes')
        assert.deepEqual(calls.splice(0), ['runtime_status', 'tab-Runtimes', 'package-agility'])
      } else {
        assert.deepEqual(calls.splice(0), ['picker'])
      }
    }
  }
  for (const action of ['notice-open-setup', 'notice-open-graphics']) {
    state.tab = 'Settings'
    state.settingsTab = 'keybinds'
    state.capturingBind = { action: 'jump', index: 0 }
    const button = Object.assign(new Element(), { dataset: { action } })
    button.button = button
    const event = { target: button, button: 0, detail: 1 }
    capture.mousedown(event)
    capture.click(event)
    await handlers.click(event)
    capture.mousedown({ target: new Element(), button: 0, preventDefault: () => assert.fail('hidden capture') })
    assert.equal(state.capturingBind, null)
    assert.deepEqual(calls.splice(0), action === 'notice-open-setup' ? ['tab-Setup'] : [])
  }
  state.selection = 'F:/supported'
  await state.runAction(show('gameBuild'))
  await state.runAction(state.notice.actions[1].action)
  assert.deepEqual(calls, ['picker', ['gameDir', 'F:/supported'], 'open_logs'])
  for (const message of [
    'Play ended with exit code 1', 'internal VODKA error: 0x887E0003', 'D3D12 XDXR Error:',
    'title said: ' + line.text, 'Error: VODKA requires Direct3D 12 enhanced barriers (0x887A0004).',
  ]) {
    const result = state.refineFailureNotice({ message, startupError: null })
    assert.equal(result.text, message)
    assert.ok(result.actions.every(a => !['notice-open-runtimes', 'notice-pick-game'].includes(a.action)))
  }
})

test('GPU removal preserves the verified reason and reserves memory advice for VRAM', async () => {
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const refine = main.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'refineFailureNotice')
  const state = {
    t, launchFields, parseUpscalerPercent, config: { launch: { gpuCrashDiagnostics: false, console: 'series-x' } },
    setupChecks: [{ title: 'Pagefile', fix: true }], isBulkSetupFix: () => true, settingValue: () => 'default',
  }
  runInNewContext(ts.transpileModule(refine.getText(), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  const notice = (message, kind = 'play') => state.refineFailureNotice({ kind, message, startupError: null })
  const prefix = 'GPU failure (0x887A0005). '
  const hung = 'DXGI_ERROR_DEVICE_HUNG (0x887A0006)'
  const reset = 'DXGI_ERROR_DEVICE_RESET (0x887A0007)'
  const details = launchFields.find(field => field.key === 'gpuCrashDiagnostics')
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    for (const reason of [hung, reset]) {
      const { text, actions } = notice(prefix + reason + '.')
      assert.ok(text.includes(t('GPU failure (0x{0})', '887A0005')) && text.includes(reason), code)
      assert.ok(text.includes(t(details.label)) && text.includes(t(details.description)), code)
      assert.equal(actions.length, 1)
      assert.equal(actions[0].action, 'open-logs')
      assert.equal(actions[0].primary, true)
    }
  }
  await setLanguage('en', null)
  state.config.launch.gpuCrashDiagnostics = true
  for (const suffix of ['Check the driver and see launcher.log for details.', 'debug layer: ' + hung + '.',
    hung.replace('0006', '0007') + '.', reset + '. ' + hung + '.']) {
    assert.equal(notice(prefix + suffix).text, 'GPU failure (0x887A0005)')
  }
  assert.equal(notice(prefix + hung + '.', 'shaders').text, 'GPU failure (0x887A0005)')
  assert.equal(notice('Out of VRAM').actions[0].action, 'setup-apply-all')
  state.setupChecks = []
  assert.equal(notice(prefix + hung + '.').text, 'GPU failure (0x887A0005) · ' + hung)
  assert.match(notice('Out of VRAM').text, /To reduce GPU memory pressure: .*Texture Detail/)
  assert.equal(notice('Out of VRAM').actions[0].action, 'notice-open-graphics')
})

test('save import results and option changes render localized, escaped labels', async () => {
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) &&
    ['renderSaves', 'setLaunchOptionValue', 'launchChoiceLabel'].includes(node.name?.text))
  const source = functions.map(node => node.getText()).join('\n') + '\n;({ renderSaves, setLaunchOptionValue })'
  const path = 'F:/Old & new'
  const setupResults = {}
  const config = { paths: { dataDir: 'F:/Current' }, launch: {} }
  let notice
  const { renderSaves, setLaunchOptionValue } = runInNewContext(ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, {
    config, launchFields, getLanguage, t, esc, backendText, tx: (...args) => esc(t(...args)),
    optionRangeSaveTimer: undefined, window: { clearTimeout() {} },
    icons: {}, saveSources: [{ label: 'Backup', dataDir: path, slots: 1 }], setupResults, setupBusy: false,
    saveConfig: async text => { notice = text }, refreshSettingsViewPreservingFocus() {},
  })
  const field = launchFields.find(f => f.key === 'dlssInt8')
  const preset = field.choices.find(([id]) => id === 'm-perf')[1]
  for (const code of languages) {
    await setLanguage(code, null)
    setLaunchOptionValue('dlssInt8', 'm-perf')
    assert.equal(config.launch.dlssInt8, 'm-perf')
    assert.equal(notice, t(field.label) + ': ' + t(preset), code)
    const imported = t('Imported {0} save files.', '3')
    for (const [raw, expected] of [
      ['Imported 3 save files.', imported],
      ['Imported 3 save files. Your previous VODKA saves were kept in ' + path + '.',
        imported + t(' Your previous VODKA saves were kept in {0}.', path)],
      ['No story saves in ' + path, t('No story saves in {0}', path)],
      ['Unusable save containers: Player, SARC0000. Choose another backup.',
        t('Unusable save containers: {0}. Choose another backup.', 'Player, SARC0000')],
    ]) {
      setupResults['saves:' + JSON.stringify([config.paths.dataDir, path])] = raw
      assert.ok(renderSaves().includes('<p class="runtime-files-note">' + esc(expected) + '</p>'), code + ' ' + raw)
    }
  }
})

test('settings hints render translated warnings with segmented-setting buttons', async () => {
  const { refreshHint, vramHint } = await import('../src/settingsHints.ts')
  const { vendor } = await import('../src/runtimePlan.ts')
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const names = ['renderSettingsHints', 'hintSettings', 'dlssFgStackState', 'formatBytes', 'runAction']
  const functions = main.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
  assert.equal(functions.length, names.length)
  const tx = (...args) => esc(t(...args))
  const values = {}
  const config = { launch: { console: 'series-s', resolution: 'default', ultrawide: false, useMfgUnlocker: true, dlssInt8: 'off', mfgUnlocker: '' } }
  // An 8 GB RTX 3070 Ti as Windows reports it.
  const vramBytes = 8017 * 2 ** 20
  const requests = []
  const state = {
    t, esc, tx, icons: { info: '' }, vendor, refreshHint, vramHint, config, hardware: undefined,
    settingValue: key => values[key] ?? 'default', packages: [], runtimesChecked: false,
    async invoke(command, args) { requests.push([command, { ...args }]) },
  }
  runInNewContext(ts.transpileModule(functions.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  const monitor = (refreshHz, maxRefreshHz, width = 2560, height = 1440) => ({ name: 'Test monitor', width, height, refreshHz, maxRefreshHz })
  const windowsSettings = /<button type="button" class="btn sm" data-action="open-link" data-link="display-settings">(.*?)<\/button>/s
  const show = (generation, frameRate, display, ultrawide = false) => {
    Object.assign(values, { frame_generation: generation, frame_rate: frameRate })
    config.launch.ultrawide = ultrawide
    state.hardware = { gpu: 'NVIDIA GeForce RTX 3070 Ti', vendorId: 0x10de, vramBytes, display }
    const html = state.renderSettingsHints()
    if (!html) return html
    assert.ok(html.includes('<div class="callout is-warn" role="note">'))
    const button = html.match(/<button [^>]*data-seg-kind="setting" data-seg-key="([^"]+)" data-seg-value="([^"]+)">(.*?)<\/button>/s)
    // A second button opens the Windows page for a faster refresh rate, after the main one.
    const windows = html.match(windowsSettings)
    if (windows) assert.ok(html.indexOf(windows[0]) > html.indexOf(button[0]))
    return { text: html.match(/<p class="callout-text">(.*?)<\/p>/s)[1], button: button.slice(1), ...windows && { display: windows[1] } }
  }
  const refresh = (presented, cap, factor, hz) =>
    tx('Frame generation outputs {0} FPS ({1} × {2}), more than your {3} Hz display can show.', presented, cap, factor, hz)
  const monitorText = 'Your monitor supports {0} Hz at {1}. Select it in Windows Settings > System > Display > Advanced display.'
  const faster = (hz, size) => tx(monitorText, hz, size)
  const turnOff = ['frame_generation', 'default']
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    if (code !== 'en') assert.notEqual(t('Turn off frame generation'), 'Turn off frame generation', code)
    // The Windows path keeps its four steps, named as Windows 11 names them.
    assert.equal(t(monitorText).split(' > ').length, 4, code)
    if (code === 'ru') assert.ok(t(monitorText).includes('«Параметры > Система > Дисплей > Расширенный дисплей»'))
    // 30 × 3 on a 60 Hz monitor that offers 144 Hz: 2× fits.
    assert.deepEqual(show('3x', 'default', monitor(60, 144)), {
      text: refresh(90, 30, 3, 60) + ' ' + faster(144, '2560×1440'),
      button: ['frame_generation', '2x', tx('Use {0}× ({1} FPS)', 2, 60)],
      display: tx('Open display settings'),
    }, code)
    // 60 × 2 at 60 Hz: a cap of 30 fits.
    assert.deepEqual(show('2x', '60', monitor(60, 60)), {
      text: refresh(120, 60, 2, 60),
      button: ['frame_rate', '30', tx('Set FPS cap to {0} ({1} FPS)', 30, 60)],
    }, code)
    // 40 × 3 at 60 Hz: nothing but turning it off fits.
    assert.deepEqual(show('3x', '40', monitor(60, 60)), {
      text: refresh(120, 40, 3, 60),
      button: [...turnOff, tx('Turn off frame generation')],
    }, code)
    // Ultrawide at 3440×1440 with 8 GB: the video memory warning replaces the refresh rate one.
    const size = state.formatBytes(vramBytes)
    assert.ok(size.includes('7.8'), code)
    const vram = tx("Frame generation at {0} can overflow this card's {1} of video memory and drop the frame rate sharply.", '3440×1440', size) +
      ' ' + tx('Recommended for this card: frame generation off, Ultra Performance upscaling and a 30 FPS cap.')
    assert.deepEqual(show('3x', 'default', monitor(60, 60, 3440, 1440), true), {
      text: vram,
      button: [...turnOff, tx('Turn off frame generation')],
    }, code)
    // The same at 60 Hz on a monitor that offers 144 Hz: the warning still names the faster refresh rate, and turning
    // frame generation off stays its main button.
    assert.deepEqual(show('3x', 'default', monitor(60, 144, 3440, 1440), true), {
      text: vram + ' ' + faster(144, '3440×1440'),
      button: [...turnOff, tx('Turn off frame generation')],
      display: tx('Open display settings'),
    }, code)
    // 30 × 2 fits 60 Hz: without a refresh rate overflow the warning does not name the faster rate.
    assert.deepEqual(show('2x', 'default', monitor(60, 144, 3440, 1440), true), {
      text: vram,
      button: [...turnOff, tx('Turn off frame generation')],
    }, code)
    assert.equal(show('default', 'default', monitor(60, 144)), '', code)
    assert.equal(show('3x', 'default', monitor(144, 144)), '', code)
  }
  // Open display settings goes through the click handler's named actions to the Windows page for the refresh rate.
  await setLanguage('en', null)
  show('3x', 'default', monitor(60, 144))
  const [, action, link] = state.renderSettingsHints().match(/<button [^>]*data-action="([^"]+)" data-link="([^"]+)">/)
  await state.runAction(action, { dataset: { link } })
  assert.deepEqual(requests, [['open_link', { name: 'display-settings' }]])
  // Once Runtimes checked: without Streamline, Auto generates with FSR at 2×, which a 60 Hz monitor shows.
  state.runtimesChecked = true
  state.packages = ['streamline', 'mfg', 'fsr'].map(id => ({ id, status: id === 'streamline' ? 'Missing' : 'Verified' }))
  assert.equal(show('3x', 'default', monitor(60, 144)), '')
  assert.ok(show('3x', 'default', monitor(50, 144)))
  state.hardware = undefined
  assert.equal(state.renderSettingsHints(), '')
})

test('trigger hints keep the correct pressure shortcuts in every language', async () => {
  const actions = keybindGroups.flatMap(group => group.actions)
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    for (const [key, hold, digits] of [['LT', 'U', '7/8'], ['RT', 'O', '9/0']]) {
      const { description } = actions.find(action => action.key === key)
      const hint = t(description)
      if (code !== 'en') assert.notEqual(hint, description, code + ' ' + key)
      assert.match(hint, /50\s*%|%50/, code + ' ' + key)
      const shortcuts = hint.match(/\b[UO]\b|\d\/\d|RightStickMouse|Alt/g)
      assert.deepEqual(new Set(shortcuts), new Set([hold, digits, 'RightStickMouse', 'Alt']), code + ' ' + key)
    }
  }
})

test('on-foot layout is a single localized switch reflecting the saved preference', async () => {
  const main = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const functions = main.statements.filter(node =>
    ts.isFunctionDeclaration(node) && ['renderBindingSwitch', 'renderKeybindsTab'].includes(node.name?.text))
  const state = {
    bindingsLoading: false, bindingsSource: undefined, bindingsState: { keys: {}, aimSensitivity: 0.0015, sensitivity: 0.135 },
    autoPadLayoutControl, keybindGroups, boot: { singleKeyActions: [] }, capturingBind: null, lookKeysOpen: false,
    promptStyleOptions, autoCenterOptions, sprintModeOptions, icons: {}, dualsenseFields: [], renderFieldByKey: () => '',
    t, tx: (...args) => esc(t(...args)), esc, renderSwitch, renderChoices,
  }
  runInNewContext(ts.transpileModule(functions.map(node => node.getText()).join('\n'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText, state)
  for (const code of ['en', ...languages]) {
    await setLanguage(code, null)
    for (const enabled of [false, true]) {
      state.bindingsState.autoPadLayout = enabled
      const html = state.renderKeybindsTab()
      const controls = html.match(/<input [^>]*data-kb-bool="autoPadLayout"[^>]*>/g)
      assert.equal(controls?.length, 1, code)
      assert.equal(controls[0].includes(' checked'), enabled, code)
      assert.doesNotMatch(html, /data-kb-capture="autopadlayout"/i)
      assert.ok(controls[0].includes(esc(t(autoPadLayoutControl.label))), code)
      assert.ok(html.includes(esc(t(autoPadLayoutControl.description))), code)
    }
  }
})

test('aircraft bindings match F10 defaults and have translated controls', async () => {
  const runtime = read('../../crates/larp-hle/src/modules/gameinput/mnk.rs').replaceAll('\r\n', '\n')
  const aircraft = keybindGroups.find(group => group.title === 'Vehicles & Aircraft').actions
  for (const [key, pad, binding] of [
    ['AircraftPitchForward', 'LS Up', 'Shift'],
    ['AircraftPitchBack', 'LS Down', 'Ctrl'],
    ['AircraftGear', 'LS', 'G'],
    ['AircraftRollLeft', 'LS Left', 'none'],
    ['AircraftRollRight', 'LS Right', 'none'],
    ['AircraftFire', 'Air RB', 'none'],
  ]) {
    const rows = aircraft.filter(action => action.key === key)
    assert.equal(rows.length, 1, key)
    const [row] = rows
    assert.equal(row.pad, pad)
    const control = runtime.split('\n').find(line => line.includes('ControlMeta { key: "' + key + '"'))
    assert.ok(control?.includes('default_text: "' + binding + '"'), key)
    assert.ok(control.includes(row.description), key)
    if (binding !== 'none') assert.ok(runtime.includes('\n' + key + ' = ' + binding + '\n'), key)
    for (const code of languages) {
      const catalog = (await import('../src/locales/' + code + '.ts')).default
      for (const text of [row.label, row.description]) {
        assert.ok(catalog[text]?.trim() && catalog[text] !== text, code + ' ' + key)
      }
    }
  }
})

test('the NVIDIA exception before the game breakpoint keeps both codes in every language', async () => {
  const message = 'An access violation in the NVIDIA driver (nvwgf2umx.dll, 0xC0000005) preceded the game breakpoint (0x80000003). Include launcher.log in your report.'
  assert.ok(read('../src-tauri/src/process.rs').includes(JSON.stringify(message)))
  for (const code of languages) {
    await setLanguage(code, null)
    const text = backendText(message)
    assert.notEqual(text, message, code)
    for (const token of ['nvwgf2umx.dll', '0xC0000005', '0x80000003', 'launcher.log']) {
      assert.ok(text.includes(token), code + ' ' + token)
    }
  }
})

test('catalogs cover launcher controls, messages and runtime descriptions', async () => {
  const required = requiredMessages()
  const tokens = text => (text.match(/\{\d+\}|<\/?[a-z]+>/gi) ?? []).sort()
  for (const code of languages) {
    const catalog = (await import('../src/locales/' + code + '.ts')).default
    assert.deepEqual(required.filter(key => !Object.hasOwn(catalog, key) || !catalog[key].trim()), [], code)
    for (const [source, text] of Object.entries(catalog)) {
      assert.deepEqual(tokens(text), tokens(source), code + ' ' + source)
    }
    await setLanguage(code, null)
    assert.equal(t('Play'), catalog.Play)
    assert.equal(backendText('containers   scanning for shaders (files scanned: 9, unique shaders: 7, processed: 4)'),
      t('{0} files scanned · {1} shaders found · {2} processed', '9', '7', '4'))
    assert.equal(backendText('Headlights accepts only one key. Remove extra bindings before saving.'),
      t('{0}: {1}', 'Headlights', t('Keep only one key for this action.')), code)
    assert.ok(backendText('Custom, up to 42 GB.').includes('42'))
    assert.notEqual(backendText('Custom, up to 42 GB.'), 'Custom, up to 42 GB.')
    for (const [sample, template] of [
      ['AOC 24G2 runs at 60 Hz, but 144 Hz is available at this resolution. Choose it in Windows display settings for smoother motion.',
        '{0} runs at {1} Hz, but {2} Hz is available at this resolution. Choose it in Windows display settings for smoother motion.'],
      ['AOC 24G2 runs at 60 Hz.', '{0} runs at {1} Hz.'],
    ]) assert.equal(backendText(sample), t(template, 'AOC 24G2', '60', '144'), code + ' ' + template)
    for (const native of [
      'Set to turn off after restart: DLSS Frame Generation cannot run without it.',
      'Turned on; restart Windows for it to take effect.',
      'MSI Afterburner is running without RivaTuner, so no overlay hooks the game. If you see GPU crashes, try resetting any GPU overclock.',
    ]) assert.notEqual(backendText(native), native, code + ' ' + native)
    assert.notEqual(backendText('The cache folder does not exist yet. Prepare shaders first.'), 'The cache folder does not exist yet. Prepare shaders first.')
    assert.notEqual(backendText('The game could not read packs.rpf. Verify your game files and try again.'), 'The game could not read packs.rpf. Verify your game files and try again.')
    assert.equal(backendText('untouched diagnostic 0x1234'), 'untouched diagnostic 0x1234')
    const trap = 'VODKA could not resolve the import libHttpClient.GDK.dll!HCInitialize (0xC0000409). See launcher.log for details.'
    const translated = backendText(trap)
    assert.notEqual(translated, trap, code)
    assert.ok(translated.includes('libHttpClient.GDK.dll!HCInitialize') && translated.includes('0xC0000409'), code)
    const missingDll = 'Missing game DLL XboxBvhBuilder.dll in your game folder (0xC0000409). Re-copy your game dump.'
    const translatedDll = backendText(missingDll)
    assert.notEqual(translatedDll, missingDll, code)
    assert.ok(translatedDll.includes('XboxBvhBuilder.dll') && translatedDll.includes('0xC0000409'), code)
    assert.doesNotMatch(translatedDll, /\bVODKA\b/, code)
    for (const reason of ['Certificate verification failed.', 'DNS lookup failed.', 'Connection timed out.',
      'Network request failed.', 'Connection failed.', 'HTTP error 503.']) {
      const message = backendText('Could not download SDL3 3.4.20. ' + reason)
      assert.ok(message.includes('SDL3 3.4.20') && !message.includes(reason), code + ' ' + message)
      if (reason.startsWith('HTTP')) assert.ok(message.includes('503'))
    }
  }
})

test('Play: repeated zero reads have a distinct localized archive hint', async () => {
  const hint = 'The game read only zeros from a compressed archive entry twice. Verify your game files and check the storage drive.'
  const packs = 'The game could not read packs.rpf. Verify your game files and try again.'
  assert.ok(read('../src-tauri/src/process.rs').includes(JSON.stringify(hint)), 'Native archive hint changed')
  await setLanguage('en', null)
  assert.equal(backendText(hint), hint)
  for (const code of languages) {
    await setLanguage(code, null)
    const translated = backendText(hint)
    assert.ok(translated.trim(), code)
    assert.notEqual(translated, hint, code)
    assert.notEqual(translated, backendText(packs), code)
    assert.equal(translated, t(hint), code)
  }
})

test('Bindings: saving a stale edit explains how to recover in each language', async () => {
  const conflict = 'Bindings changed on disk. Your edit was not saved. Reload and try again.'
  assert.ok(read('../src-tauri/src/bindings.rs').includes('"bindings-changed"'))
  assert.ok(read('../src/main.ts').includes("error === 'bindings-changed'"))
  assert.ok(read('../src/main.ts').includes(conflict))
  for (const code of languages) {
    await setLanguage(code, null)
    assert.notEqual(backendText(conflict), conflict, code)
    assert.equal(backendText(conflict), t(conflict), code)
  }
})

test('Play: the missing shader-replace launch error is localized and keeps its path', async () => {
  const literal = /"(Missing 'shader-replace' folder next to vodka\.exe \(\{\}\)\.[^"]*)"/.exec(read('../src-tauri/src/process.rs'))?.[1]
  assert.ok(literal, 'process.rs no longer sends this message')
  const path = 'F:\\Games (SSD)\\VODKA\\shader-replace'
  const message = literal.replace('{}', path)
  const key = 'Missing shader-replace folder next to vodka.exe. Extract the full vodka-win64.zip archive (including shader-replace) into one folder.'
  await setLanguage('en', null)
  assert.equal(backendText(message), brand(message))
  for (const code of languages) {
    await setLanguage(code, null)
    assert.notEqual(backendText(message), brand(message), code + ' shows the English backend text')
    assert.equal(backendText(message), t(key) + ' (' + path + ')', code)
  }
})

test('Play: the first shader scan line is not shown as raw tool output', async () => {
  const sent = /println!\("(containers\s+scanning for shaders)"\)/.exec(read('../../apps/larp/src/translate/prepare.rs'))?.[1]
  assert.ok(sent, 'prepare.rs no longer prints this line')
  for (const code of [...languages, 'en']) {
    await setLanguage(code, null)
    assert.notEqual(backendText(sent), sent, code + ' shows the raw tool output')
    assert.equal(backendText(sent), t('Scanning game shader archives (~1–2 min on first pass)…'), code)
  }
})

test('Updater: a failed download is not shown as a download in progress', async () => {
  // main.rs formats the context chain as "outer: cause" in its IPC reply.
  const contexts = [...read('../src-tauri/src/updater.rs').matchAll(/\.context\("(Downloading [^"]+)"\)/g)].map(match => match[1])
  assert.ok(contexts.includes('Downloading SHA256SUMS.txt') && contexts.includes('Downloading vodka-win64.zip'))
  const cause = 'error sending request for url (https://example.invalid/file)'
  for (const code of languages) {
    await setLanguage(code, null)
    for (const context of contexts) {
      const message = context + ': ' + cause
      assert.equal(backendText(message), brand(message), code)
      assert.equal(backendText(context), brand(t('Downloading {0}', context.slice('Downloading '.length))), code)
    }
  }
})

test('key capture distinguishes numpad digits and respects layout letters', () => {
  const file = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const capture = file.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'domKeyToToken')
  const token = runInNewContext(ts.transpileModule(capture.getText(file) + '\ndomKeyToToken', {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText)
  for (const [code, key, expected] of [
    ['Numpad8', '8', 'Num8'], ['Numpad2', '2', 'Num2'], ['Numpad8', 'ArrowUp', 'Num8'],
    ['Digit8', '8', '8'], ['Digit2', 'é', '2'], ['KeyQ', 'a', 'A'], ['KeyA', 'Q', 'Q'],
    ['KeyW', 'ц', 'W'], ['NumpadEnter', 'Enter', 'Enter'],
  ]) assert.equal(token({ code, key }), expected, code)
})

test('Apply all leaves links, Windows pages and file removal to their own buttons', () => {
  const file = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const bulk = file.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'isBulkSetupFix')
  const isBulkSetupFix = runInNewContext(ts.transpileModule(bulk.getText(file) + '\nisBulkSetupFix', {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.None },
  }).outputText)
  for (const id of ['gpu', 'driver', 'shaders', 'refresh']) assert.equal(isBulkSetupFix({ id, fix: 'Fix' }), false, id)
  for (const id of ['pagefile', 'hags', 'mmcss', 'gpupref', 'nvprofile', 'preset']) assert.equal(isBulkSetupFix({ id, fix: 'Fix' }), true, id)
  assert.equal(isBulkSetupFix({ id: 'pagefile', fix: null }), false)
})

test('Absinth renames the product, but not paths, VODKA credits or other projects', async () => {
  const path = 'C:\\Games\\VODKA\\vodka.exe'
  await setLanguage('en', null)
  assert.equal(t('VODKA v{0} is up to date.', '0.7.0'), 'Absinth v0.7.0 is up to date.')
  assert.equal(t('Missing: {0}', path), 'Missing: ' + path)
  assert.equal(t('Support VODKA'), 'Support VODKA')
  assert.equal(t('Check for updates (GitHub, mirror git.gtahub.st)'), 'Check for updates (GitHub)')
  assert.equal(backendText('Select vodka.exe or vodka-launcher.exe from vodka-win64.zip in ' + path + ', not vodka-rdna.'),
    'Select absinth.exe or absinth-launcher.exe from absinth-win64.zip in ' + path + ', not vodka-rdna.')
  assert.equal(backendText('Downloading VODKA v0.8.0…'), 'Downloading Absinth v0.8.0…')
  await setLanguage('de', null)
  assert.equal(t('VODKA v{0} is up to date.', '0.7.0'), 'Absinth v0.7.0 ist aktuell.')
  assert.equal(t('based on VODKA'), 'auf VODKA-Basis')
  assert.equal(backendText('Downloading VODKA v0.8.0…'), t('Downloading VODKA v{0}…', '0.8.0'))
  assert.ok(!backendText('Downloading VODKA v0.8.0…').includes('VODKA'))
  await setLanguage('zh-CN', null)
  assert.equal(t('Check for updates (GitHub, mirror git.gtahub.st)'), '检查更新（GitHub）')
  await setLanguage('en', null)
})

test('Achievements tab renders Gamerscore, spoiler hiding, per-card reveal, filters and German text', async () => {
  const { renderAchievements, renderAchievementsList } = await import('../src/achievements.ts')
  const sample = {
    unlockedCount: 1,
    totalCount: 3,
    earnedGamerscore: 20,
    totalGamerscore: 75,
    items: [
      {
        index: 2, xboxId: 2, maxProgress: 1, gamerscore: 20, tier: 'bronze', secret: true,
        titleEn: 'Paradise Lost', descEn: 'Complete Chapter 1.',
        titleDe: 'Paradise Lost', descDe: 'Schließe Kapitel 1 ab.',
        progress: 1, percent: 100, unlocked: true, unlockedAt: 1_765_500_000,
      },
      {
        index: 14, xboxId: 14, maxProgress: 250, gamerscore: 40, tier: 'silver', secret: false,
        titleEn: 'Cunning Stunts', descEn: 'Complete 250 Stunts.',
        titleDe: 'Cunning Stunts', descDe: 'Schließe 250 Stunts ab.',
        progress: 100, percent: 40, unlocked: false, unlockedAt: null,
      },
      {
        index: 21, xboxId: 21, maxProgress: 1, gamerscore: 15, tier: 'bronze', secret: true,
        titleEn: 'Road to Rehabilitation', descEn: 'Complete the final mission for Andy.',
        titleDe: 'Der Weg zur Besserung', descDe: 'Schließe die letzte Mission für Andy ab.',
        progress: 0, percent: 0, unlocked: false, unlockedAt: null,
      },
    ],
  }

  await setLanguage('de', null)
  const hiddenHtml = renderAchievements(sample, { filter: 'all', query: '', showSecrets: false, peeked: new Set() })
  // Unlocked secret achievement is visible in German; locked secret stays hidden until peeked or revealed.
  assert.ok(hiddenHtml.includes('Schließe Kapitel 1 ab.'))
  assert.ok(hiddenHtml.includes('100 / 250 (40 %)'))
  assert.ok(hiddenHtml.includes('Geheimer Erfolg'))
  assert.ok(!hiddenHtml.includes('Der Weg zur Besserung'))
  assert.ok(hiddenHtml.includes('data-ach-peek="21"'))

  // Peeking reveals that single German card without revealing all secrets.
  const peekedHtml = renderAchievementsList(sample, { filter: 'all', query: '', showSecrets: false, peeked: new Set([21]) })
  assert.ok(peekedHtml.includes('Der Weg zur Besserung'))
  assert.ok(peekedHtml.includes('Schließe die letzte Mission für Andy ab.'))
  assert.ok(peekedHtml.includes('Ausblenden'))

  // Progress filter shows only Cunning Stunts; unlocked filter shows only Paradise Lost.
  const progressOnly = renderAchievementsList(sample, { filter: 'progress', query: '', showSecrets: false, peeked: new Set() })
  assert.ok(progressOnly.includes('Cunning Stunts') && !progressOnly.includes('Paradise Lost'))
  const unlockedOnly = renderAchievementsList(sample, { filter: 'unlocked', query: '', showSecrets: false, peeked: new Set() })
  assert.ok(unlockedOnly.includes('Paradise Lost') && !unlockedOnly.includes('Cunning Stunts'))

  // Secret search does not leak unrevealed secret titles.
  const hiddenSearch = renderAchievementsList(sample, { filter: 'all', query: 'Andy', showSecrets: false, peeked: new Set() })
  assert.ok(hiddenSearch.includes('Keine Erfolge entsprechen dem aktuellen Filter.'))
  const revealedSearch = renderAchievementsList(sample, { filter: 'all', query: 'Andy', showSecrets: true, peeked: new Set() })
  assert.ok(revealedSearch.includes('Der Weg zur Besserung'))

  // English uses English titles/descriptions.
  await setLanguage('en', null)
  const enHtml = renderAchievements(sample, { filter: 'all', query: '', showSecrets: true, peeked: new Set() })
  assert.ok(enHtml.includes('Road to Rehabilitation'))
  assert.ok(enHtml.includes('Complete the final mission for Andy.'))
})

// The updater's progress lines reach the update banner as English text over IPC.
// Read them from the native source so a pattern here cannot drift from what is sent.
function updaterProgress() {
  const updater = read('../src-tauri/src/updater.rs')
  const lines = [...updater.matchAll(/emit_progress\(\s*app,\s*"(\w+)",\s*(?:format!\(\s*)?"([^"]+)"/g)]
    .map(([, stage, message]) => ({ stage, message }))
  assert.equal(lines.length, [...updater.matchAll(/emit_progress\(\s*app\s*,/g)].length, 'unrecognized updater progress line')
  for (const stage of ['checking', 'downloading', 'verifying', 'installing', 'restarting']) {
    assert.ok(lines.some(line => line.stage === stage), 'no ' + stage + ' line found in updater.rs')
  }
  return lines
}

test('every updater progress line is shown in the selected language', async () => {
  const lines = updaterProgress()
  const restart = lines.find(line => line.stage === 'restarting').message.replace('{}', '0.7.1')
  for (const code of languages) {
    await setLanguage(code, null)
    for (const { message } of lines) {
      const sent = message.replace('{}', '0.7.1')
      assert.notEqual(backendText(sent), sent, code + ' shows the English line: ' + sent)
    }
    assert.equal(backendText(restart), t('Updated to v{0} — restarting VODKA…', '0.7.1'), code)
  }
  await setLanguage('en', null)
})

test('updater lines without a version are translated whole, never as a file name', async () => {
  const fixed = updaterProgress().map(line => line.message).filter(message => !message.includes('{}'))
  assert.ok(fixed.includes('Verifying SHA-256 checksum…'))
  for (const code of languages) {
    const catalog = (await import('../src/locales/' + code + '.ts')).default
    await setLanguage(code, null)
    assert.equal(backendText('Verifying SDL3.dll'), t('Verifying {0}', 'SDL3.dll'), code)
    for (const message of fixed) {
      assert.ok(catalog[message]?.trim(), code + ' has no translation for: ' + message)
      assert.equal(backendText(message), catalog[message], code)
    }
  }
  await setLanguage('en', null)
})
