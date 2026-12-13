import { outputSize } from './controls'
import type { DisplayInfo } from './types'

// The checks behind the frame generation warnings in Graphics, Upscaling and the Play page's quick
// settings. They follow what the game presents with the current settings and change nothing.

/** settings.ini values as the launcher shows them ('default' when unset), the launch options and the GPU. */
export interface HintSettings {
  frameRate: string
  generation: string
  generator: string
  upscaler: string
  vendor: 'nvidia' | 'amd' | 'intel' | 'unknown'
  /** The GPU's name: its series sets how far DLSS frame generation goes without the unlocker. */
  gpu: string | null
  /** The frame generation unlocker is on. DLSS INT8 generates frames only together with it, in its place. */
  unlocker: boolean
  /** DLSS INT8 is on (any mode but Off). */
  int8: boolean
  /** The frame generation runtimes Runtimes verified, or null until it has checked: then each counts as installed. */
  runtimes: FgRuntimes | null
  console: string
  resolution: string
  ultrawide: boolean
}

/** What each frame generator loads at launch (larp-gpu `streamline`, `dlssfg`, `ffx`, `xefg`). */
export interface FgRuntimes {
  /** NVIDIA Streamline: DLSS frame generation runs only through it, and the unlocker is loaded only beside it. */
  streamline: boolean
  /** The unlocker's DLL: the MFG-Unlocker package, or a file of the user's own. */
  mfg: boolean
  /** The DLSS INT8 package. */
  int8: boolean
  /** AMD FidelityFX, which FSR frame generation runs on. */
  fsr: boolean
  /** Intel XeSS, whose libxess_fg.dll and libxell.dll XeSS frame generation runs on. */
  xess: boolean
}

export interface Size {
  width: number
  height: number
}

/** Frame generation presents more frames than the display shows. The size is the display's. */
export interface RefreshHint extends Size {
  presented: number
  cap: number
  factor: number
  refreshHz: number
  /** The largest smaller factor, from 2, whose frames fit. */
  fitFactor: number | null
  /** The largest lower cap of 30, 40 and 60 whose frames fit with the current factor. */
  fitCap: number | null
  /** A faster refresh rate the display offers at its current size. */
  maxRefreshHz: number | null
}

/** Frame generation on at a large output with little video memory. The size is the game's output. */
export interface VramHint extends Size {
  vramBytes: number
}

/** Windows reports 59.94 Hz as 59, so 60 frames a second still fit there. */
export const TOLERANCE_HZ = 1
/** The game's own frame-rate cap, which Auto keeps. */
export const TITLE_CAP = 30
export const LOW_VRAM = 9 * 2 ** 30
export const LARGE_OUTPUT = 3440 * 1440
/** The output sizes the game lists itself (larp-game `TITLE_SIZES`). Any other size starts the resolution patches. */
export const TITLE_SIZES: readonly string[] = ['3840x2160', '2560x1440', '1920x1080', '1664x936', '1280x720']

const CAPS = ['20', '30', '40', '60']
/** Lower caps are too slow a base for frame generation to suggest. */
const FIT_CAPS = [60, 40, 30]

function parseSize(value: string): Size | null {
  const match = /^(\d+)x(\d+)$/.exec(value)
  return match ? { width: Number(match[1]), height: Number(match[2]) } : null
}

/** The FPS cap the game runs at: Auto keeps its own 30. Null for a value the game does not take. */
export function frameCap(value: string): number | null {
  if (value === 'default') return TITLE_CAP
  return CAPS.includes(value) ? Number(value) : null
}

/** The most frames DLSS frame generation presents per game frame on this card, 1 where it does not run. */
function dlssLimit(s: HintSettings): number {
  if (s.vendor !== 'nvidia') return 1
  const name = s.gpu ?? ''
  // Only RTX cards run DLSS, with or without the unlocker. A card without a name is held to 2× below.
  if (name && !/\bRTX/i.test(name)) return 1
  const runtimes = s.runtimes
  if (runtimes && !runtimes.streamline) return 1
  // The unlocker generates up to 4×. With DLSS INT8 on, INT8's own frame generation does instead and the unlocker is
  // not loaded, so without the INT8 package neither runs and the card's own limit applies.
  if (s.unlocker && (!runtimes || (runtimes.mfg && (!s.int8 || runtimes.int8)))) return 4
  if (/\bAda\b/i.test(name)) return 2
  if (/\bBlackwell\b/i.test(name)) return 4
  // Turing and Ampere workstation cards do not support it.
  if (/\b(?:Quadro|TITAN)\b|\bRTX\s*A\d/i.test(name)) return 1
  // RTX 50 reaches 4× and RTX 40 2×. RTX 20 and 30 need the unlocker. An unknown name is held to 2×.
  const series = /\bRTX\s*([2-5])0\d0/i.exec(name)?.[1]
  return series === '5' ? 4 : series === '4' ? 2 : series ? 1 : 2
}

/** Frames presented per game frame: 1 without frame generation, else what the chosen generator reaches. */
export function generationFactor(s: HintSettings): number {
  const asked = /^[234]x$/.test(s.generation) ? Number(s.generation[0]) : 1
  // Frame generation takes its inputs from the upscaler. The game's own (TAAU) gives it none.
  if (asked < 2 || s.upscaler === 'off') return 1
  const runtimes = s.runtimes
  const fsr = !runtimes || runtimes.fsr ? 2 : 1
  if (s.generator === 'fsr') return fsr
  if (s.generator === 'xess') return runtimes && !runtimes.xess ? 1 : s.vendor === 'intel' ? asked : 2
  const dlss = dlssLimit(s)
  if (dlss > 1) return Math.min(asked, dlss)
  // Without DLSS frame generation Auto uses FSR (2×) where its runtime is installed, and a chosen DLSS generator
  // generates nothing.
  return s.generator === 'dlss' ? 1 : fsr
}

/** The size of the game's output, or null while it depends on a monitor that is not known. */
export function outputFor(s: HintSettings, display: DisplayInfo | null): Size | null {
  const chosen = parseSize(s.resolution)
  // A size the game does not list starts the resolution patches at that size, whatever the Ultrawide toggle says.
  if (chosen && !TITLE_SIZES.includes(s.resolution)) return chosen
  if (s.ultrawide) {
    if (!display) return null
    // Ultrawide takes the primary monitor's size when it is within the range it accepts (auto_res).
    if (display.width >= 640 && display.width <= 7680 && display.height >= 360 && display.height <= 4320) {
      return { width: display.width, height: display.height }
    }
  }
  return parseSize(outputSize(s.console, s.resolution))
}

/** More presented frames than the display shows, and what would fit. Null when they fit. */
export function refreshHint(s: HintSettings, display: DisplayInfo | null): RefreshHint | null {
  const factor = generationFactor(s)
  const cap = frameCap(s.frameRate)
  if (factor < 2 || cap === null || !display || display.refreshHz <= 1) return null
  const { refreshHz, width, height } = display
  const fits = (fps: number) => fps <= refreshHz + TOLERANCE_HZ
  if (fits(cap * factor)) return null
  return {
    presented: cap * factor,
    cap,
    factor,
    refreshHz,
    width,
    height,
    fitFactor: [3, 2].find(f => f < factor && fits(cap * f)) ?? null,
    fitCap: FIT_CAPS.find(c => c < cap && fits(c * factor)) ?? null,
    maxRefreshHz: display.maxRefreshHz > refreshHz + TOLERANCE_HZ ? display.maxRefreshHz : null,
  }
}

/** Under 9 GiB of video memory at an output of 3440x1440 pixels or more, where frame generation overflows it. */
export function vramTight(s: HintSettings, vramBytes: number | null, display: DisplayInfo | null): boolean {
  if (!vramBytes || vramBytes <= 0 || vramBytes >= LOW_VRAM) return false
  const output = outputFor(s, display)
  return output !== null && output.width * output.height >= LARGE_OUTPUT
}

/** Frame generation on while the video memory is tight. */
export function vramHint(s: HintSettings, vramBytes: number | null, display: DisplayInfo | null): VramHint | null {
  const output = outputFor(s, display)
  if (!output || !vramBytes || generationFactor(s) < 2 || !vramTight(s, vramBytes, display)) return null
  return { width: output.width, height: output.height, vramBytes }
}
