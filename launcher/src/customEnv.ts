// Custom environment variables (Settings -> Advanced, #1026). The rules mirror
// `config::custom_env` in the Rust backend, which checks the list again on every save.

export type CustomEnvProblemCode = 'format' | 'name' | 'reserved' | 'path' | 'duplicate'

export interface CustomEnvProblem {
  /** The line in the text box, counted from 1. */
  line: number
  code: CustomEnvProblemCode
  /** The name as typed, or '' for a line that is not KEY=VALUE. */
  key: string
}

export interface CustomEnv {
  /** The lines to save, comments and blank lines included, without trailing blank lines. */
  lines: string[]
  /** The variables in order. */
  vars: [string, string][]
  problems: CustomEnvProblem[]
}

/** The launcher sets these to read the game's progress output, so the list cannot. */
export const RESERVED_ENV_KEYS: readonly string[] = ['LARP_LOG', 'NO_COLOR']

/**
 * The launcher sets these from its own folder and file settings, and shows and edits what they
 * point to (settings.ini, saves, the crash log, key bindings, mods), so the list cannot.
 */
export const PATH_ENV_KEYS: readonly string[] = [
  'LARP_GAME_DIR', 'LARP_DATA_DIR', 'LARP_CACHE_DIR', 'LARP_SHADER_REPLACE', 'LARP_MNK_BINDINGS', 'LARP_MODS_DIR',
]

const NAME = /^[A-Za-z_][A-Za-z0-9_]*$/

// Rust's trim_ascii: only ASCII whitespace, so both sides read every line the same way.
function trimAscii(text: string): string {
  return text.replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, '')
}

export function parseCustomEnv(text: string): CustomEnv {
  const lines = text.split(/\r?\n/)
  while (lines.length && trimAscii(lines[lines.length - 1]) === '') lines.pop()
  const vars: [string, string][] = []
  const problems: CustomEnvProblem[] = []
  // Windows ignores the case of names, so FOO and foo are the same variable.
  const seen = new Set<string>()
  lines.forEach((raw, index) => {
    const line = trimAscii(raw)
    // A lone carriage return stays inside a line. The backend rejects a line break inside a saved
    // line, comments included, so it is a problem here too.
    const broken = /[\r\n]/.test(line)
    if (!broken && (line === '' || line.startsWith('#'))) return
    const at = line.indexOf('=')
    const key = at < 0 ? '' : trimAscii(line.slice(0, at))
    const value = at < 0 ? '' : trimAscii(line.slice(at + 1))
    const upper = key.toUpperCase()
    let code: CustomEnvProblemCode | undefined
    if (broken || key === '' || value.includes('\0')) code = 'format'
    else if (!NAME.test(key)) code = 'name'
    else if (RESERVED_ENV_KEYS.includes(upper)) code = 'reserved'
    else if (PATH_ENV_KEYS.includes(upper)) code = 'path'
    else if (seen.has(upper)) code = 'duplicate'
    if (code) {
      problems.push({ line: index + 1, code, key: code === 'format' ? '' : key })
      return
    }
    seen.add(upper)
    vars.push([key, value])
  })
  return { lines, vars, problems }
}
