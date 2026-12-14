import { icons } from './controls'
import { getLanguage, t } from './i18n'
import type { SessionRecord, SessionSettingsSnapshot } from './types'
import { esc } from './ui'

export interface SessionSample {
  tSec: number
  fps: number
  frameMs: number
  vramMb: number | null
}

export type SessionChartMetric = 'fps' | 'frameMs' | 'vramMb'

export type SessionRecordWithTimeline = SessionRecord & {
  timeline?: SessionSample[]
}

export interface SessionHistoryViewState {
  records: SessionRecordWithTimeline[]
  compareOpen: boolean
  baseId: string | null
  targetId: string | null
  confirmClear: boolean
  busy: boolean
  chartMetric?: SessionChartMetric
  selectedSessionId?: string | null
}

interface ChartPoint {
  x: number
  y: number
  axisTag: string
  tooltip: string
}

const SVG_W = 600
const SVG_H = 152
const PAD_LEFT = 54
const PAD_RIGHT = 14
const PAD_TOP = 14
const PAD_BOTTOM = 24

function tx(source: string, ...args: (string | number)[]): string {
  return esc(t(source, ...args))
}

function formatDurationSecs(totalSecs: number): string {
  const s = Math.max(0, Math.floor(totalSecs))
  const hours = Math.floor(s / 3600)
  const mins = Math.floor((s % 3600) / 60)
  const secs = s % 60
  if (hours > 0) return t('{0}h {1}m', hours, mins)
  if (mins > 0) return `${mins}m ${secs}s`
  return t('{0}s', secs)
}

function formatElapsedAxis(totalSecs: number): string {
  const s = Math.max(0, Math.floor(totalSecs))
  const mins = Math.floor(s / 60)
  const secs = s % 60
  if (mins === 0) return `${secs}s`
  return `${mins}:${String(secs).padStart(2, '0')}`
}

function formatSessionDate(unixSecs: number, lang: string): string {
  if (!unixSecs) return ''
  try {
    return new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(unixSecs * 1000))
  } catch {
    return new Date(unixSecs * 1000).toLocaleString()
  }
}

function formatFps(val: number | null | undefined): string {
  return val != null && Number.isFinite(val) ? val.toFixed(1) : '—'
}

function formatMs(val: number | null | undefined): string {
  return val != null && Number.isFinite(val) ? `${val.toFixed(1)} ms` : '—'
}

function formatSettingChoice(raw: string): string {
  const v = (raw || 'default').trim()
  const lower = v.toLowerCase()
  if (lower === 'series-s') return 'Series S'
  if (lower === 'series-x') return 'Series X'
  if (lower === 'default') return t('Auto')
  if (/^\d+x\d+$/i.test(v)) return v.replace(/x/i, '×')
  if (lower === 'dlss' || lower === 'fsr' || lower === 'xess') return v.toUpperCase()
  if (lower === 'vrr') return 'VRR'
  if (lower === 'vsync') return 'VSync'
  if (lower === 'off') return t('Off')
  if (lower === '2x' || lower === '3x' || lower === '4x') return lower.replace('x', '×')
  return v.charAt(0).toUpperCase() + v.slice(1)
}

export function formatSessionTags(s: SessionSettingsSnapshot): string[] {
  const tags: string[] = []
  if (s.profileName) tags.push(s.profileName)
  tags.push(formatSettingChoice(s.console))
  if (s.resolution && s.resolution !== 'default') {
    tags.push(formatSettingChoice(s.resolution))
  }
  if (s.ultrawide) tags.push(t('Ultrawide'))
  const up = (s.upscaler || 'default').toLowerCase()
  const upMode = (s.upscalerMode || 'default').toLowerCase()
  if (up === 'off') {
    tags.push('TAAU')
  } else {
    const upName = up === 'default' ? t('Auto') : up.toUpperCase()
    tags.push(upMode !== 'default' ? `${upName} ${formatSettingChoice(upMode)}` : upName)
  }
  const fg = (s.frameGeneration || 'default').toLowerCase()
  if (fg !== 'default' && fg !== 'off') {
    tags.push(`FG ${formatSettingChoice(fg)}`)
  }
  const tex = (s.textureDetail || 'default').toLowerCase()
  if (tex !== 'default' && tex !== 'full') {
    tags.push(tex === '1 level down' ? 'Tex −1' : tex === '2 levels down' ? 'Tex −2' : s.textureDetail)
  }
  return tags
}

function sessionOptionLabel(rec: SessionRecord, idx: number, lang: string): string {
  const when = formatSessionDate(rec.endedAt || rec.startedAt, lang)
  const fps = rec.avgFps > 0 ? `${rec.avgFps.toFixed(1)} FPS` : '—'
  const prefix = idx === 0 ? t('Latest') : `#${idx + 1}`
  const tag = rec.settings.profileName || formatSettingChoice(rec.settings.console)
  return `${prefix} · ${when} · ${fps} (${tag})`
}

function normalizeChartMetric(metric: SessionChartMetric | undefined): SessionChartMetric {
  if (metric === 'frameMs' || metric === 'vramMb') return metric
  return 'fps'
}

function formatChartValue(metric: SessionChartMetric, val: number): string {
  if (!Number.isFinite(val)) return '—'
  if (metric === 'vramMb') return `${Math.round(val)} MB`
  if (metric === 'frameMs') return `${val.toFixed(1)} ms`
  return `${val.toFixed(1)} FPS`
}

function formatAxisTick(metric: SessionChartMetric, val: number): string {
  if (!Number.isFinite(val)) return ''
  if (metric === 'vramMb') return `${Math.round(val)}`
  return val.toFixed(1)
}

function sampleMetricValue(sample: SessionSample, metric: SessionChartMetric): number | null {
  if (metric === 'fps') return Number.isFinite(sample.fps) && sample.fps > 0 ? sample.fps : null
  if (metric === 'frameMs') return Number.isFinite(sample.frameMs) && sample.frameMs > 0 ? sample.frameMs : null
  return sample.vramMb != null && Number.isFinite(sample.vramMb) && sample.vramMb > 0 ? sample.vramMb : null
}

function recordMetricValue(rec: SessionRecordWithTimeline, metric: SessionChartMetric): number | null {
  if (metric === 'fps') return Number.isFinite(rec.avgFps) && rec.avgFps > 0 ? rec.avgFps : null
  if (metric === 'frameMs') {
    if (rec.avgFrameMs != null && Number.isFinite(rec.avgFrameMs) && rec.avgFrameMs > 0) return rec.avgFrameMs
    return Number.isFinite(rec.avgFps) && rec.avgFps > 0 ? 1000 / rec.avgFps : null
  }
  return rec.vramPeakMb != null && Number.isFinite(rec.vramPeakMb) && rec.vramPeakMb > 0 ? rec.vramPeakMb : null
}

function renderSessionGraph(records: SessionRecordWithTimeline[], state: SessionHistoryViewState): string {
  const metric = normalizeChartMetric(state.chartMetric)
  const selected =
    records.find(r => r.id === state.selectedSessionId) ??
    (state.compareOpen ? records.find(r => r.id === state.targetId) : undefined) ??
    records[0]

  const timelinePoints: ChartPoint[] = []
  if (Array.isArray(selected.timeline)) {
    for (const sample of selected.timeline) {
      const y = sampleMetricValue(sample, metric)
      if (y == null) continue
      const x = Number.isFinite(sample.tSec) && sample.tSec >= 0 ? sample.tSec : timelinePoints.length
      timelinePoints.push({
        x,
        y,
        axisTag: formatElapsedAxis(x),
        tooltip: `${formatElapsedAxis(x)} · ${formatChartValue(metric, y)}`,
      })
    }
  }

  let mode: 'timeline' | 'trend' | 'single' | 'empty' = 'empty'
  let points: ChartPoint[] = []

  if (timelinePoints.length >= 2) {
    mode = 'timeline'
    points = timelinePoints
  } else {
    const recentChrono = records.slice(0, 20).reverse()
    const trendPoints: ChartPoint[] = []
    recentChrono.forEach((rec, idx) => {
      const y = recordMetricValue(rec, metric)
      if (y == null) return
      const isLast = idx === recentChrono.length - 1
      const label = isLast ? t('Latest') : `#${recentChrono.length - idx}`
      trendPoints.push({
        x: idx,
        y,
        axisTag: label,
        tooltip: `${label} · ${formatChartValue(metric, y)}`,
      })
    })
    if (trendPoints.length >= 2) {
      mode = 'trend'
      points = trendPoints
    } else if (trendPoints.length === 1) {
      mode = 'single'
      points = trendPoints
    }
  }

  const metricTabs: { id: SessionChartMetric; text: string }[] = [
    { id: 'fps', text: t('FPS') },
    { id: 'frameMs', text: t('Frame time') },
    { id: 'vramMb', text: t('VRAM') },
  ]

  const heading = mode === 'timeline' ? tx('Session timeline') : tx('Recent sessions trend')

  let statsHtml = ''
  let chartInner = ''

  if (mode === 'empty') {
    chartInner = `<div class="sh-graph-empty">${tx('No samples recorded for this metric.')}</div>`
  } else {
    const ys = points.map(p => p.y)
    const minVal = Math.min(...ys)
    const maxVal = Math.max(...ys)
    const avgVal = ys.reduce((acc, v) => acc + v, 0) / ys.length

    statsHtml = `
      <div class="sh-graph-stats" dir="ltr">
        <span><em>${tx('Min')}</em> ${esc(formatChartValue(metric, minVal))}</span>
        <span><em>${tx('Avg')}</em> ${esc(formatChartValue(metric, avgVal))}</span>
        <span><em>${tx('Max')}</em> ${esc(formatChartValue(metric, maxVal))}</span>
      </div>`

    const spanY = maxVal - minVal
    const padY = spanY > 0.001 ? spanY * 0.14 : Math.max(Math.abs(maxVal) * 0.15, 1)
    const domainMin = Math.max(0, minVal - padY)
    const domainMax = maxVal + padY
    const domainRange = Math.max(domainMax - domainMin, 0.001)

    const plotW = SVG_W - PAD_LEFT - PAD_RIGHT
    const plotH = SVG_H - PAD_TOP - PAD_BOTTOM
    const baseY = PAD_TOP + plotH

    const minX = points[0].x
    const maxX = points[points.length - 1].x
    const rangeX = maxX - minX

    const coords = points.map((pt, idx) => {
      let sx: number
      if (points.length === 1) {
        sx = PAD_LEFT + plotW / 2
      } else if (rangeX > 0) {
        sx = PAD_LEFT + ((pt.x - minX) / rangeX) * plotW
      } else {
        sx = PAD_LEFT + (idx / (points.length - 1)) * plotW
      }
      const sy = PAD_TOP + ((domainMax - pt.y) / domainRange) * plotH
      return { sx, sy, pt }
    })

    const gridValues = [
      { val: domainMax, y: PAD_TOP },
      { val: (domainMax + domainMin) / 2, y: PAD_TOP + plotH / 2 },
      { val: domainMin, y: baseY },
    ]

    const gridSvg = gridValues
      .map(
        g => `
        <line class="sh-graph-grid" x1="${PAD_LEFT}" y1="${g.y.toFixed(1)}" x2="${SVG_W - PAD_RIGHT}" y2="${g.y.toFixed(1)}" />
        <text class="sh-graph-axis" x="${PAD_LEFT - 7}" y="${(g.y + 3.5).toFixed(1)}" text-anchor="end">${esc(formatAxisTick(metric, g.val))}</text>`,
      )
      .join('')

    let seriesSvg = ''
    let xAxisSvg = ''
    const gradId = `sh-area-grad-${metric}`

    if (mode === 'single') {
      const only = coords[0]
      const yStr = only.sy.toFixed(1)
      const areaD = `M ${PAD_LEFT} ${yStr} L ${SVG_W - PAD_RIGHT} ${yStr} L ${SVG_W - PAD_RIGHT} ${baseY} L ${PAD_LEFT} ${baseY} Z`
      seriesSvg = `
        <path class="sh-graph-area" d="${areaD}" fill="url(#${gradId})" />
        <polyline class="sh-graph-line" points="${PAD_LEFT},${yStr} ${SVG_W - PAD_RIGHT},${yStr}" />
        <circle class="sh-graph-dot" cx="${only.sx.toFixed(1)}" cy="${yStr}" r="4"><title>${esc(only.pt.tooltip)}</title></circle>`
      xAxisSvg = `<text class="sh-graph-axis" x="${only.sx.toFixed(1)}" y="${SVG_H - 6}" text-anchor="middle">${esc(only.pt.axisTag)}</text>`
    } else {
      const polyPoints = coords.map(c => `${c.sx.toFixed(1)},${c.sy.toFixed(1)}`).join(' ')
      const first = coords[0]
      const last = coords[coords.length - 1]
      const areaD =
        `M ${first.sx.toFixed(1)} ${first.sy.toFixed(1)} ` +
        coords.slice(1).map(c => `L ${c.sx.toFixed(1)} ${c.sy.toFixed(1)}`).join(' ') +
        ` L ${last.sx.toFixed(1)} ${baseY} L ${first.sx.toFixed(1)} ${baseY} Z`

      const dotIndices = new Set<number>()
      if (coords.length <= 20) {
        coords.forEach((_, idx) => dotIndices.add(idx))
      } else {
        dotIndices.add(0)
        dotIndices.add(coords.length - 1)
        let minIdx = 0
        let maxIdx = 0
        coords.forEach((c, idx) => {
          if (c.pt.y < coords[minIdx].pt.y) minIdx = idx
          if (c.pt.y > coords[maxIdx].pt.y) maxIdx = idx
        })
        dotIndices.add(minIdx)
        dotIndices.add(maxIdx)
      }

      const dotsSvg = [...dotIndices]
        .sort((a, b) => a - b)
        .map(idx => {
          const c = coords[idx]
          return `<circle class="sh-graph-dot" cx="${c.sx.toFixed(1)}" cy="${c.sy.toFixed(1)}" r="${coords.length <= 20 ? '3.4' : '3.8'}"><title>${esc(c.pt.tooltip)}</title></circle>`
        })
        .join('')

      seriesSvg = `
        <path class="sh-graph-area" d="${areaD}" fill="url(#${gradId})" />
        <polyline class="sh-graph-line" points="${polyPoints}" />
        ${dotsSvg}`

      const mid = coords[Math.floor(coords.length / 2)]
      xAxisSvg = `
        <text class="sh-graph-axis" x="${PAD_LEFT}" y="${SVG_H - 6}" text-anchor="start">${esc(first.pt.axisTag)}</text>
        ${coords.length >= 3 ? `<text class="sh-graph-axis" x="${mid.sx.toFixed(1)}" y="${SVG_H - 6}" text-anchor="middle">${esc(mid.pt.axisTag)}</text>` : ''}
        <text class="sh-graph-axis" x="${SVG_W - PAD_RIGHT}" y="${SVG_H - 6}" text-anchor="end">${esc(last.pt.axisTag)}</text>`
    }

    const fallbackNote =
      mode === 'single'
        ? `<div class="sh-graph-note">${tx('Timeline sampling starts on your next session.')}</div>`
        : ''

    chartInner = `
      <svg class="sh-graph-svg" viewBox="0 0 ${SVG_W} ${SVG_H}" role="img" aria-label="${tx('Performance graph')}">
        <defs>
          <linearGradient id="${gradId}" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="var(--accent)" stop-opacity="0.30" />
            <stop offset="100%" stop-color="var(--accent)" stop-opacity="0.02" />
          </linearGradient>
        </defs>
        ${gridSvg}
        ${seriesSvg}
        ${xAxisSvg}
      </svg>
      ${fallbackNote}`
  }

  return `
    <div class="sh-graph-card" id="session-graph-panel" data-chart-mode="${mode}" data-active-metric="${metric}">
      <div class="sh-graph-head">
        <div class="sh-graph-title-row">
          <span class="sh-graph-title">${heading}</span>
          ${statsHtml}
        </div>
        <div class="sh-metric-tabs" role="group" aria-label="${tx('Performance graph')}">
          ${metricTabs
            .map(
              tab => `<button type="button" class="sh-metric-tab${tab.id === metric ? ' is-active' : ''}" data-session-metric="${tab.id}" aria-pressed="${tab.id === metric}">${esc(tab.text)}</button>`,
            )
            .join('')}
        </div>
      </div>
      <div class="sh-graph-well" dir="ltr">
        ${chartInner}
      </div>
    </div>`
}

interface CompareRow {
  label: string
  aVal: number | null
  bVal: number | null
  unit: string
  decimals: number
  higherIsBetter: boolean
}

function renderDeltaCell(row: CompareRow, lang: string): string {
  if (row.aVal == null || row.bVal == null || !Number.isFinite(row.aVal) || !Number.isFinite(row.bVal)) {
    return `<td class="sh-delta is-neutral" dir="ltr">—</td>`
  }
  const diff = row.bVal - row.aVal
  const eps = row.decimals === 0 ? 0.5 : 0.05
  if (Math.abs(diff) < eps) {
    return `<td class="sh-delta is-neutral" dir="ltr">0${row.unit ? ` ${esc(row.unit)}` : ''}</td>`
  }
  const better = row.higherIsBetter ? diff > 0 : diff < 0
  const cls = better ? 'is-better' : 'is-worse'
  const sign = diff > 0 ? '+' : '−'
  const absFormatted =
    row.decimals === 0
      ? Math.round(Math.abs(diff)).toLocaleString(lang)
      : Math.abs(diff).toFixed(row.decimals)
  const pct =
    row.aVal !== 0 ? ` (${diff > 0 ? '+' : '−'}${Math.abs((diff / row.aVal) * 100).toFixed(1)}%)` : ''
  return `<td class="sh-delta ${cls}" dir="ltr">${sign}${absFormatted}${row.unit ? ` ${esc(row.unit)}` : ''}${pct}</td>`
}

function formatMetricCell(val: number | null, unit: string, decimals: number, lang: string): string {
  if (val == null || !Number.isFinite(val)) return '—'
  const num = decimals === 0 ? Math.round(val).toLocaleString(lang) : val.toFixed(decimals)
  return unit ? `${num} ${unit}` : num
}

function renderComparison(records: SessionRecord[], state: SessionHistoryViewState, lang: string): string {
  if (!state.compareOpen || records.length < 2) return ''
  const base = records.find(r => r.id === state.baseId) ?? records[1]
  const target = records.find(r => r.id === state.targetId) ?? records[0]

  const rows: CompareRow[] = [
    { label: t('Avg FPS'), aVal: base.avgFps, bVal: target.avgFps, unit: 'FPS', decimals: 1, higherIsBetter: true },
    { label: t('1% Low'), aVal: base.low1Fps, bVal: target.low1Fps, unit: 'FPS', decimals: 1, higherIsBetter: true },
    { label: t('0.1% Low'), aVal: base.low01Fps, bVal: target.low01Fps, unit: 'FPS', decimals: 1, higherIsBetter: true },
    { label: t('p95'), aVal: base.p95Ms, bVal: target.p95Ms, unit: 'ms', decimals: 1, higherIsBetter: false },
    { label: t('p99'), aVal: base.p99Ms, bVal: target.p99Ms, unit: 'ms', decimals: 1, higherIsBetter: false },
    { label: t('Hitches'), aVal: base.hitchCount, bVal: target.hitchCount, unit: '', decimals: 0, higherIsBetter: false },
    { label: t('VRAM Peak MB'), aVal: base.vramPeakMb, bVal: target.vramPeakMb, unit: 'MB', decimals: 0, higherIsBetter: false },
  ]

  const baseOptions = records
    .map((r, i) => `<option value="${esc(r.id)}"${r.id === base.id ? ' selected' : ''}>${esc(sessionOptionLabel(r, i, lang))}</option>`)
    .join('')
  const targetOptions = records
    .map((r, i) => `<option value="${esc(r.id)}"${r.id === target.id ? ' selected' : ''}>${esc(sessionOptionLabel(r, i, lang))}</option>`)
    .join('')

  return `
    <div class="sh-compare" id="session-compare-panel">
      <div class="sh-compare-pickers">
        <div class="sh-picker">
          <label class="sh-picker-label" for="session-base-select">${tx('Baseline (A)')}</label>
          <div class="select-wrap">
            <select id="session-base-select" class="select-native" data-session-select="base">${baseOptions}</select>
            <span class="select-chevron">${icons.chevron}</span>
          </div>
          <div class="sh-tags">${formatSessionTags(base.settings).map(tag => `<span class="runtime-tag">${esc(tag)}</span>`).join('')}</div>
        </div>
        <div class="sh-picker">
          <label class="sh-picker-label" for="session-target-select">${tx('Target (B)')}</label>
          <div class="select-wrap">
            <select id="session-target-select" class="select-native" data-session-select="target">${targetOptions}</select>
            <span class="select-chevron">${icons.chevron}</span>
          </div>
          <div class="sh-tags">${formatSessionTags(target.settings).map(tag => `<span class="runtime-tag">${esc(tag)}</span>`).join('')}</div>
        </div>
      </div>

      <div class="sh-table-wrap">
        <table class="sh-table">
          <thead>
            <tr>
              <th>${tx('Metric')}</th>
              <th>${tx('Baseline (A)')}</th>
              <th>${tx('Target (B)')}</th>
              <th>${tx('Delta (B − A)')}</th>
            </tr>
          </thead>
          <tbody>
            ${rows
              .map(
                row => `
                <tr>
                  <th scope="row">${esc(row.label)}</th>
                  <td dir="ltr">${esc(formatMetricCell(row.aVal, row.unit, row.decimals, lang))}</td>
                  <td dir="ltr">${esc(formatMetricCell(row.bVal, row.unit, row.decimals, lang))}</td>
                  ${renderDeltaCell(row, lang)}
                </tr>`,
              )
              .join('')}
          </tbody>
        </table>
      </div>
    </div>`
}

export function renderSessionHistoryCard(state: SessionHistoryViewState): string {
  const lang = getLanguage()
  const records = state.records

  if (records.length === 0) {
    return `
      <section class="sh-card sh-empty card" id="session-history-card" aria-label="${tx('Session Performance History')}">
        <div class="sh-head">
          <div class="sh-title-group">
            ${icons.chart}
            <h2 class="section-title">${tx('Last session')}</h2>
          </div>
          <span class="sh-empty-note">${tx('No game sessions recorded yet. Performance metrics appear here after playing.')}</span>
        </div>
      </section>`
  }

  const latest = records[0]
  const tags = formatSessionTags(latest.settings)
  const when = formatSessionDate(latest.endedAt || latest.startedAt, lang)
  const duration = formatDurationSecs(latest.durationSecs)

  return `
    <section class="sh-card card" id="session-history-card" aria-label="${tx('Session Performance History')}">
      <div class="sh-head">
        <div class="sh-title-group">
          ${icons.chart}
          <h2 class="section-title">${tx('Last session')}</h2>
          <span class="sh-meta-inline" dir="ltr">${esc(when ? `${when} · ${duration}` : duration)}</span>
        </div>
        <div class="sh-actions">
          <button type="button" class="btn sm" id="session-export-csv" data-action="session-export-csv"${state.busy ? ' disabled' : ''}>
            ${icons.download}
            <span>${tx('Export CSV')}</span>
          </button>
          <button type="button" class="btn sm" id="session-export-json" data-action="session-export-json"${state.busy ? ' disabled' : ''}>
            ${icons.download}
            <span>${tx('Export JSON')}</span>
          </button>
          ${
            records.length >= 2
              ? `<button type="button" class="btn sm${state.compareOpen ? ' primary' : ''}" id="session-compare-btn" data-action="session-toggle-compare" aria-expanded="${state.compareOpen}">
                  <span>${state.compareOpen ? tx('Hide compare') : tx('Compare sessions')}</span>
                </button>`
              : ''
          }
          ${
            state.confirmClear
              ? `<button type="button" class="btn sm danger" id="session-clear-confirm" data-action="session-clear-confirm"${state.busy ? ' disabled' : ''}>${tx('Confirm clear')}</button>
                 <button type="button" class="btn sm ghost" data-action="session-clear-cancel"${state.busy ? ' disabled' : ''}>${tx('Cancel')}</button>`
              : `<button type="button" class="btn sm ghost" id="session-clear-btn" data-action="session-clear-ask"${state.busy ? ' disabled' : ''}>${tx('Clear')}</button>`
          }
        </div>
      </div>

      <div class="sh-tags">
        ${tags.map(tag => `<span class="runtime-tag">${esc(tag)}</span>`).join('')}
        <span class="runtime-tag" dir="ltr">${tx('{0} frames', latest.frames.toLocaleString(lang))}</span>
      </div>

      <dl class="sh-metrics">
        <div class="sh-metric">
          <dt>${tx('Avg FPS')}</dt>
          <dd dir="ltr">${esc(formatFps(latest.avgFps))}</dd>
          ${latest.avgFrameMs != null ? `<span class="sh-metric-sub" dir="ltr">${esc(formatMs(latest.avgFrameMs))}</span>` : ''}
        </div>
        <div class="sh-metric">
          <dt>${tx('1% Low')}</dt>
          <dd dir="ltr">${esc(formatFps(latest.low1Fps))}</dd>
        </div>
        <div class="sh-metric">
          <dt>${tx('0.1% Low')}</dt>
          <dd dir="ltr">${esc(formatFps(latest.low01Fps))}</dd>
        </div>
        <div class="sh-metric">
          <dt>${tx('p95')}</dt>
          <dd dir="ltr">${esc(formatMs(latest.p95Ms))}</dd>
          ${latest.p95Fps != null ? `<span class="sh-metric-sub" dir="ltr">${esc(`${latest.p95Fps.toFixed(1)} FPS`)}</span>` : ''}
        </div>
        <div class="sh-metric">
          <dt>${tx('p99')}</dt>
          <dd dir="ltr">${esc(formatMs(latest.p99Ms))}</dd>
          ${latest.p99Fps != null ? `<span class="sh-metric-sub" dir="ltr">${esc(`${latest.p99Fps.toFixed(1)} FPS`)}</span>` : ''}
        </div>
        <div class="sh-metric">
          <dt>${tx('Hitches')}</dt>
          <dd dir="ltr">${esc(latest.hitchCount.toLocaleString(lang))}</dd>
        </div>
        <div class="sh-metric">
          <dt>${tx('VRAM Peak MB')}</dt>
          <dd dir="ltr">${esc(latest.vramPeakMb != null ? `${latest.vramPeakMb.toLocaleString(lang)} MB` : '—')}</dd>
        </div>
      </dl>

      ${renderSessionGraph(records, state)}

      ${renderComparison(records, state, lang)}
    </section>`
}
