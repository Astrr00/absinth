import { icons } from './controls'
import { t } from './i18n'
import { esc } from './ui'

export type CrashSeverity = 'ok' | 'warn' | 'error'

export interface CrashAnalysis {
  severity: CrashSeverity
  code: string
  title: string
  summary: string
  evidence: string[]
  recommendations: string[]
  quickAction: string | null
  logPath: string | null
}

export interface SupportBundleResult {
  destination: string
  sizeBytes: number
  includedFiles: string[]
  diagnosisCode: string
}

export interface CrashAnalyzerViewState {
  analysis: CrashAnalysis | null
  analyzing: boolean
  exporting: boolean
  error: string | null
  lastBundle: SupportBundleResult | null
}

const ALLOWED_QUICK_ACTIONS = new Set([
  'notice-open-setup',
  'notice-open-graphics',
  'notice-open-runtimes',
  'notice-pick-game',
  'open-mods',
  'open-logs',
])

function tx(source: string, ...args: (string | number)[]): string {
  return esc(t(source, ...args))
}

function normalizeSeverity(severity: string | undefined): CrashSeverity {
  if (severity === 'error' || severity === 'warn' || severity === 'ok') return severity
  return 'ok'
}

function severityLabel(severity: CrashSeverity): string {
  if (severity === 'error') return t('Crash detected')
  if (severity === 'warn') return t('Warning')
  return t('Healthy')
}

export function quickActionLabel(action: string): string {
  switch (action) {
    case 'notice-open-setup':
      return t('Open PC Setup')
    case 'notice-open-graphics':
      return t('Open Graphics Settings')
    case 'notice-open-runtimes':
      return t('Open Runtimes')
    case 'notice-pick-game':
      return t('Select Game Folder')
    case 'open-mods':
      return t('Open Mods')
    case 'open-logs':
      return t('Open Logs Folder')
    default:
      return t('Open PC Setup')
  }
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B'
  if (bytes < 1024) return `${Math.round(bytes)} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`
}

export function renderCrashAnalyzerCard(state: CrashAnalyzerViewState): string {
  const busy = state.analyzing || state.exporting
  const analysis = state.analysis
  const severity = analysis ? normalizeSeverity(analysis.severity) : null
  const safeQuickAction =
    analysis?.quickAction && ALLOWED_QUICK_ACTIONS.has(analysis.quickAction)
      ? analysis.quickAction
      : null

  const badgeHtml = severity
    ? `<span class="ca-badge is-${severity}" id="crash-severity-badge" data-severity="${severity}">${esc(severityLabel(severity))}</span>`
    : ''

  const errorHtml = state.error
    ? `<div class="ca-error" id="crash-analyzer-error" role="alert">${esc(state.error)}</div>`
    : ''

  const bundleHtml = state.lastBundle
    ? `<div class="ca-bundle-note" id="crash-bundle-note">
        ${icons.check}
        <span>${tx('Support bundle saved ({0} files)', state.lastBundle.includedFiles.length)}</span>
        <span class="ca-bundle-size" dir="ltr">${esc(formatBytes(state.lastBundle.sizeBytes))}</span>
      </div>`
    : ''

  let bodyHtml = ''
  if (!analysis) {
    bodyHtml = `<p class="ca-idle-note">${tx('Inspect the latest launcher and runtime logs for common D3D12, memory, driver, archive, or mod faults, or export a privacy-redacted support ZIP.')}</p>`
  } else {
    const evidenceHtml =
      analysis.evidence.length > 0
        ? `<div class="ca-block">
            <div class="ca-block-label">${tx('Log evidence')}</div>
            <pre class="ca-evidence selectable" id="crash-evidence" dir="ltr">${esc(analysis.evidence.join('\n'))}</pre>
          </div>`
        : ''

    const recsHtml =
      analysis.recommendations.length > 0
        ? `<div class="ca-block">
            <div class="ca-block-label">${tx('Recommended fixes')}</div>
            <ul class="ca-recs" id="crash-recommendations">
              ${analysis.recommendations.map(rec => `<li>${esc(t(rec))}</li>`).join('')}
            </ul>
          </div>`
        : ''

    const footerParts: string[] = []
    if (safeQuickAction) {
      footerParts.push(
        `<button type="button" class="btn sm primary" id="crash-quick-action-btn" data-action="${esc(safeQuickAction)}">${icons.arrowRight}<span>${esc(quickActionLabel(safeQuickAction))}</span></button>`,
      )
    }
    if (analysis.logPath) {
      footerParts.push(
        `<span class="ca-log-path" dir="ltr">${tx('Log: {0}', analysis.logPath)}</span>`,
      )
    }

    const footerHtml =
      footerParts.length > 0 ? `<div class="ca-result-foot">${footerParts.join('')}</div>` : ''

    bodyHtml = `
      <div class="ca-result is-${severity}" id="crash-analysis-result" data-crash-code="${esc(analysis.code)}">
        <div class="ca-result-head">
          <h3 class="ca-result-title">${esc(t(analysis.title))}</h3>
          <p class="ca-result-summary">${esc(t(analysis.summary))}</p>
        </div>
        ${evidenceHtml}
        ${recsHtml}
        ${footerHtml}
      </div>`
  }

  return `
    <section class="ca-card card" id="crash-analyzer-card" aria-label="${tx('Crash Analyzer')}">
      <div class="ca-head">
        <div class="ca-title-group">
          ${icons.shieldCheck}
          <h2 class="section-title">${tx('Crash Analyzer')}</h2>
          ${badgeHtml}
        </div>
        <div class="ca-actions">
          <button type="button" class="btn sm primary" id="crash-analyze-btn" data-action="crash-analyze"${busy ? ' disabled' : ''}>
            ${icons.search}
            <span>${state.analyzing ? tx('Analyzing…') : tx('Analyze Last Crash')}</span>
          </button>
          <button type="button" class="btn sm" id="crash-export-bundle-btn" data-action="crash-export-bundle"${busy ? ' disabled' : ''}>
            ${icons.download}
            <span>${state.exporting ? tx('Exporting…') : tx('Export Support Bundle')}</span>
          </button>
        </div>
      </div>
      ${errorHtml}
      ${bodyHtml}
      ${bundleHtml}
    </section>`
}
