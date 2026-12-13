import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { parseCustomEnv, PATH_ENV_KEYS, RESERVED_ENV_KEYS } from '../src/customEnv.ts'

test('custom environment keeps comments and order and trims like the backend', () => {
  const { lines, vars, problems } = parseCustomEnv(
    '# overlay\r\n\n  DXVK_HUD = fps,frametimes \n_PRIVATE=\nLARP_RT=off\nPATH_EXTRA=C:\\Tools;D:\\a=b\n\n \n')
  // Saved as typed, so comments and blank lines come back. Only trailing blank lines are dropped.
  assert.deepEqual(lines, ['# overlay', '', '  DXVK_HUD = fps,frametimes ', '_PRIVATE=', 'LARP_RT=off', 'PATH_EXTRA=C:\\Tools;D:\\a=b'])
  assert.deepEqual(vars, [['DXVK_HUD', 'fps,frametimes'], ['_PRIVATE', ''], ['LARP_RT', 'off'], ['PATH_EXTRA', 'C:\\Tools;D:\\a=b']])
  assert.deepEqual(problems, [])
  assert.deepEqual(parseCustomEnv(''), { lines: [], vars: [], problems: [] })
  assert.deepEqual(parseCustomEnv('\n \n\t').lines, [])
})

test('custom environment reports each bad line with its number and name', () => {
  const { vars, problems } = parseCustomEnv([
    'FOO', '=value', '1ST=x', 'MY VAR=x', 'FÖÖ=x', 'NUL=a\0b', 'larp_log=debug', 'NO_COLOR=0',
    'Foo=1', 'FOO=2', '# FOO=3', 'BAR=ok', 'larp_data_dir=D:\\Data', 'LARP_MNK_BINDINGS=D:\\keys.ini',
  ].join('\n'))
  assert.deepEqual(problems, [
    { line: 1, code: 'format', key: '' },
    { line: 2, code: 'format', key: '' },
    { line: 3, code: 'name', key: '1ST' },
    { line: 4, code: 'name', key: 'MY VAR' },
    { line: 5, code: 'name', key: 'FÖÖ' },
    { line: 6, code: 'format', key: '' },
    { line: 7, code: 'reserved', key: 'larp_log' },
    { line: 8, code: 'reserved', key: 'NO_COLOR' },
    // Windows ignores the case of names, so FOO repeats Foo.
    { line: 10, code: 'duplicate', key: 'FOO' },
    // The launcher's own folder and file settings decide these.
    { line: 13, code: 'path', key: 'larp_data_dir' },
    { line: 14, code: 'path', key: 'LARP_MNK_BINDINGS' },
  ])
  assert.deepEqual(vars, [['Foo', '1'], ['BAR', 'ok']])
  for (const key of PATH_ENV_KEYS) {
    for (const name of [key, key.toLowerCase()]) {
      assert.deepEqual(parseCustomEnv(name + '=C:\\Other').problems, [{ line: 1, code: 'path', key: name }])
    }
  }
})

test('a line break inside a line is a problem, as in the backend, comments included', () => {
  // The split leaves a lone carriage return inside a line. Around a line it is whitespace.
  const { lines, vars, problems } = parseCustomEnv('DXVK_HUD=fps\nFOO=a\rb\n# note\rBAR=1\r\n\rBAZ=2\r\n')
  assert.deepEqual(lines, ['DXVK_HUD=fps', 'FOO=a\rb', '# note\rBAR=1', '\rBAZ=2'])
  assert.deepEqual(problems, [
    { line: 2, code: 'format', key: '' },
    { line: 3, code: 'format', key: '' },
  ])
  assert.deepEqual(vars, [['DXVK_HUD', 'fps'], ['BAZ', '2']])
})

test('the frontend reserves the same names as the backend', () => {
  const rust = readFileSync(new URL('../src-tauri/src/config.rs', import.meta.url), 'utf8')
  const backend = name => {
    const [, list] = rust.match(new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`))
    return [...list.matchAll(/"([^"]+)"/g)].map(([, key]) => key)
  }
  assert.deepEqual(backend('RESERVED_ENV_KEYS'), [...RESERVED_ENV_KEYS])
  assert.deepEqual([...RESERVED_ENV_KEYS], ['LARP_LOG', 'NO_COLOR'])
  assert.deepEqual(backend('PATH_ENV_KEYS'), [...PATH_ENV_KEYS])
  // Each is one the launcher sets from its own settings before the custom list is applied.
  const process = readFileSync(new URL('../src-tauri/src/process.rs', import.meta.url), 'utf8')
  for (const key of PATH_ENV_KEYS) assert.ok(process.includes(`.env("${key}", `), key)
})
