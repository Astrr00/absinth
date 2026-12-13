import type { Language } from './types'

export const LAUNCHER_LANGUAGES: readonly [Language, string][] = [
  ['auto', 'System Default'],
  ['en', 'English'],
  ['ar', 'العربية'],
  ['zh-CN', '简体中文'],
  ['zh-TW', '繁體中文'],
  ['es', 'Español'],
  ['pt-BR', 'Português (Brasil)'],
  ['fr', 'Français'],
  ['de', 'Deutsch'],
  ['ru', 'Русский'],
  ['it', 'Italiano'],
  ['pl', 'Polski'],
  ['tr', 'Türkçe'],
  ['ko', '한국어'],
]

type Locale = Exclude<Language, 'auto'>
type Messages = Readonly<Record<string, string>>

// Load only the language the player needs.
const catalogs: Record<Locale, () => Promise<Messages>> = {
  en: async () => ({}),
  'ar': async () => (await import('./locales/ar')).default,
  'zh-CN': async () => (await import('./locales/zh-CN')).default,
  'zh-TW': async () => (await import('./locales/zh-TW')).default,
  'es': async () => (await import('./locales/es')).default,
  'pt-BR': async () => (await import('./locales/pt-BR')).default,
  'fr': async () => (await import('./locales/fr')).default,
  'de': async () => (await import('./locales/de')).default,
  'ru': async () => (await import('./locales/ru')).default,
  'it': async () => (await import('./locales/it')).default,
  'pl': async () => (await import('./locales/pl')).default,
  'tr': async () => (await import('./locales/tr')).default,
  'ko': async () => (await import('./locales/ko')).default,
}

let language: Locale = 'en'
let messages: Messages = {}
let request = 0

export function systemLocale(tags: readonly string[]): Locale {
  for (const tag of tags) {
    try {
      const locale = new Intl.Locale(tag.replaceAll('_', '-'))
      const code = locale.language
      if (code === 'zh') return locale.maximize().script === 'Hant' ? 'zh-TW' : 'zh-CN'
      if (code === 'pt') return 'pt-BR'
      if (Object.hasOwn(catalogs, code)) return code as Locale
    } catch {
      // Ignore malformed OS language tags.
    }
  }
  return 'en'
}

/** Keep the saved preference separate from the language currently displayed. */
export async function setLanguage(value: string, system: string | null): Promise<Language | null> {
  const serial = ++request
  const preference = Object.hasOwn(catalogs, value) ? value as Locale : 'auto'
  const next = preference === 'auto' ? systemLocale(system ? [system] : navigator.languages) : preference
  const table = await catalogs[next]()
  if (serial !== request) return null
  messages = table
  language = next
  document.documentElement.lang = next
  document.documentElement.dir = next === 'ar' ? 'rtl' : 'ltr'
  return preference
}

export function getLanguage(): Locale {
  return language
}

// Absinth is a rebranded build of VODKA. The English source strings stay
// VODKA's, because they are also the catalog keys: upstream text and all
// translations then merge unchanged, and only the display is renamed here.

// These name VODKA itself: its community, its author and Absinth's origin.
const UPSTREAM = new Set([
  'based on VODKA',
  'Join the VODKA server on Fluxer',
  'VODKA community',
  'Support VODKA on Ko-fi',
  'Support VODKA',
])

// A path component (C:\Games\VODKA\vodka.exe) names a real folder or file,
// so only words that stand alone in the sentence are renamed.
const RENAMES: readonly [RegExp, string][] = [
  [/(?<![\\/\w])VODKA(?![\\/\w])/g, 'Absinth'],
  [/(?<![\\/\w])vodka(?=(?:-launcher)?\.exe\b|-win64\b|-portable\.txt\b)/g, 'absinth'],
  // Absinth is published on GitHub only, without VODKA's git.gtahub.st mirror.
  [/GitHub[^()（）]*git\.gtahub\.st[^()（）]*/g, 'GitHub'],
]

/** The launcher text with Absinth's name. `source` is the catalog key, when there is one. */
export function brand(text: string, source = text): string {
  if (UPSTREAM.has(source)) return text
  for (const [pattern, name] of RENAMES) text = text.replace(pattern, name)
  return text
}

/** The catalog text for `source`, before Absinth's name is applied. */
export function translate(source: string): string {
  return Object.hasOwn(messages, source) ? messages[source] : source
}

export function t(source: string, ...args: (string | number)[]): string {
  // Rename the template only: arguments are paths and names that must stay as they are.
  const text = brand(translate(source), source)
  if (!args.length) return text
  return text.replace(/\{(\d+)\}/g, (key, index) => {
    const value = args[Number(index)]
    if (value == null) return key
    // Keep paths, hardware names and dimensions readable inside Arabic sentences.
    return language === 'ar' && value !== '' ? '\u2068' + value + '\u2069' : String(value)
  })
}
