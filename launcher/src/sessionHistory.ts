import { icons } from './controls'
import { getLanguage, t } from './i18n'
import type { SessionRecord, SessionSettingsSnapshot } from './types'
import { esc } from './ui'

export interface SessionHistoryViewState {
  records: SessionRecord[]
  compareOpen: boolean
  baseId: string | null
  targetId: string | null
  confirmClear: boolean
  busy: boolean
}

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

      ${renderComparison(records, state, lang)}
    </section>`
}
