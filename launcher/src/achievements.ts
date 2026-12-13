import { icons } from './controls'
import { getLanguage, t } from './i18n'
import type { AchievementFilter, AchievementItem, AchievementsPayload, AchievementTier } from './types'
import { esc, renderSwitch } from './ui'

export interface AchievementsViewState {
  filter: AchievementFilter
  query: string
  showSecrets: boolean
  peeked: ReadonlySet<number>
}

export function achievementText(item: AchievementItem, lang: string = getLanguage()): { title: string; desc: string } {
  if (lang === 'de') return { title: item.titleDe, desc: item.descDe }
  return { title: item.titleEn, desc: item.descEn }
}

function tierLabel(tier: AchievementTier): string {
  switch (tier) {
    case 'platinum':
      return t('Platinum')
    case 'gold':
      return t('Gold')
    case 'silver':
      return t('Silver')
    case 'bronze':
      return t('Bronze')
  }
}

function formatUnlockDate(unixSecs: number, lang: string): string {
  try {
    return new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(unixSecs * 1000))
  } catch {
    return new Date(unixSecs * 1000).toLocaleString()
  }
}

function matchesFilter(item: AchievementItem, filter: AchievementFilter): boolean {
  if (filter === 'unlocked') return item.unlocked
  if (filter === 'progress') return !item.unlocked && (item.progress > 0 || item.percent > 0)
  if (filter === 'locked') return !item.unlocked
  return true
}

export function renderAchievementsList(
  data: AchievementsPayload,
  state: AchievementsViewState,
): string {
  const lang = getLanguage()
  const needle = state.query.trim().toLowerCase()
  const visible = data.items.filter(item => {
    if (!matchesFilter(item, state.filter)) return false
    if (!needle) return true
    const revealed = item.unlocked || !item.secret || state.showSecrets || state.peeked.has(item.xboxId)
    if (!revealed) return false
    const { title, desc } = achievementText(item, lang)
    return (
      title.toLowerCase().includes(needle) ||
      desc.toLowerCase().includes(needle) ||
      item.titleEn.toLowerCase().includes(needle)
    )
  })

  if (visible.length === 0) {
    return `<div class="ach-empty card" role="status">${esc(t('No achievements match the current filter.'))}</div>`
  }

  return visible.map(item => renderAchievementCard(item, state, lang)).join('')
}

function renderAchievementCard(
  item: AchievementItem,
  state: AchievementsViewState,
  lang: string,
): string {
  const revealed = item.unlocked || !item.secret || state.showSecrets || state.peeked.has(item.xboxId)
  const { title, desc } = revealed
    ? achievementText(item, lang)
    : {
        title: t('Hidden achievement'),
        desc: t('Keep playing to unlock this secret achievement, or reveal spoilers above.'),
      }
  const hasSteps = item.maxProgress > 1 && (revealed || item.progress > 0)
  const pct = item.unlocked ? 100 : Math.max(0, Math.min(99, item.percent))
  const currentFormatted = (item.unlocked ? item.maxProgress : item.progress).toLocaleString(lang)
  const maxFormatted = item.maxProgress.toLocaleString(lang)
  const canPeek = item.secret && !item.unlocked && !state.showSecrets
  const isPeeked = state.peeked.has(item.xboxId)

  return `<article class="ach-card ${item.unlocked ? 'is-unlocked' : 'is-locked'} tier-${item.tier}${!revealed ? ' is-secret' : ''}"
    id="ach-${item.xboxId}">
    <div class="ach-medal tier-${item.tier}" title="${esc(tierLabel(item.tier))}">
      ${revealed || item.unlocked ? icons.trophy : icons.lock}
    </div>
    <div class="ach-body">
      <div class="ach-title-row">
        <strong class="ach-title">${esc(title)}</strong>
        <div class="ach-badges">
          ${canPeek ? `<button type="button" class="btn sm ach-peek-btn" id="ach-peek-${item.xboxId}" data-ach-peek="${item.xboxId}" aria-expanded="${isPeeked}">${esc(t(isPeeked ? 'Hide' : 'Reveal'))}</button>` : ''}
          <span class="ach-tier-tag tier-${item.tier}">${esc(tierLabel(item.tier))}</span>
          ${item.gamerscore > 0 ? `<span class="ach-score" dir="ltr">${esc(`${item.gamerscore} G`)}</span>` : ''}
        </div>
      </div>
      <p class="ach-desc">${esc(desc)}</p>
      ${hasSteps ? `
        <div class="ach-progress">
          <div class="ach-bar" aria-hidden="true"><span style="width:${pct}%"></span></div>
          <span class="ach-progress-label">${esc(t('{0} / {1} ({2}%)', currentFormatted, maxFormatted, pct))}</span>
        </div>` : ''}
      ${item.unlocked && item.unlockedAt ? `<span class="ach-date">${icons.check}<span>${esc(t('Unlocked {0}', formatUnlockDate(item.unlockedAt, lang)))}</span></span>` : ''}
    </div>
  </article>`
}

export function renderAchievements(
  data: AchievementsPayload | undefined,
  state: AchievementsViewState,
): string {
  const refresh = `<button type="button" class="btn sm" id="ach-refresh" data-action="ach-refresh">${icons.refresh}<span>${esc(t('Refresh'))}</span></button>`
  if (!data) {
    return `<div class="ach-page"><div class="ach-head"><p class="setting-desc">${esc(t('Loading achievements…'))}</p>${refresh}</div></div>`
  }

  const lang = getLanguage()
  const completionPct = data.totalCount > 0 ? Math.round((data.unlockedCount / data.totalCount) * 100) : 0
  const inProgressCount = data.items.filter(i => !i.unlocked && (i.progress > 0 || i.percent > 0)).length
  const lockedCount = data.totalCount - data.unlockedCount

  const tierCounts: Record<AchievementTier, { done: number; total: number }> = {
    platinum: { done: 0, total: 0 },
    gold: { done: 0, total: 0 },
    silver: { done: 0, total: 0 },
    bronze: { done: 0, total: 0 },
  }
  for (const item of data.items) {
    tierCounts[item.tier].total++
    if (item.unlocked) tierCounts[item.tier].done++
  }

  const filters: { id: AchievementFilter; label: string; count: number }[] = [
    { id: 'all', label: t('All'), count: data.totalCount },
    { id: 'unlocked', label: t('Unlocked'), count: data.unlockedCount },
    { id: 'progress', label: t('In progress'), count: inProgressCount },
    { id: 'locked', label: t('Locked'), count: lockedCount },
  ]

  return `<div class="ach-page">
    <div class="ach-head">
      <p class="setting-desc">${esc(t('Earn all 55 console achievements offline while playing. Progress saves automatically in your data folder.'))}</p>
      ${refresh}
    </div>

    <section class="card ach-summary" aria-label="${esc(t('Completion'))}">
      <div class="ach-summary-top">
        <div class="ach-stat-primary">
          <span class="ach-stat-kicker">${esc(t('Achievements'))}</span>
          <strong class="ach-stat-big" dir="ltr">${data.unlockedCount.toLocaleString(lang)}<span> / ${data.totalCount.toLocaleString(lang)}</span></strong>
        </div>
        <div class="ach-stat-primary">
          <span class="ach-stat-kicker">${esc(t('Gamerscore'))}</span>
          <strong class="ach-stat-big" dir="ltr">${data.earnedGamerscore.toLocaleString(lang)}<span> / ${data.totalGamerscore.toLocaleString(lang)} G</span></strong>
        </div>
        <div class="ach-tiers">
          ${(['platinum', 'gold', 'silver', 'bronze'] as AchievementTier[]).map(tier => `
            <div class="ach-tier-pill tier-${tier}" title="${esc(tierLabel(tier))}">
              <span class="ach-tier-dot"></span>
              <span>${esc(tierLabel(tier))}</span>
              <strong dir="ltr">${tierCounts[tier].done}/${tierCounts[tier].total}</strong>
            </div>`).join('')}
        </div>
      </div>
      <div class="ach-master-bar" role="progressbar" aria-valuemin="0" aria-valuemax="${data.totalCount}" aria-valuenow="${data.unlockedCount}">
        <span style="width:${completionPct}%"></span>
      </div>
    </section>

    <div class="ach-toolbar">
      <div class="ach-toolbar-row">
        <div class="ach-filters" role="group" aria-label="${esc(t('Achievements'))}">
          ${filters.map(f => `
            <button type="button" class="ach-filter-btn${state.filter === f.id ? ' is-active' : ''}"
              data-ach-filter="${f.id}" aria-pressed="${state.filter === f.id}">
              <span>${esc(f.label)}</span>
              <span class="ach-filter-count">${f.count.toLocaleString(lang)}</span>
            </button>`).join('')}
        </div>
        <label class="ach-spoiler-toggle">
          <span>${esc(t('Show secret achievements'))}</span>
          ${renderSwitch('ach-secrets', 'secrets', 'Show secret achievements', state.showSecrets)}
        </label>
      </div>
      <div class="ach-search-wrap">
        ${icons.search}
        <input type="search" class="input ach-search" id="ach-search" value="${esc(state.query)}"
          placeholder="${esc(t('Search achievements…'))}" aria-label="${esc(t('Search achievements…'))}" autocomplete="off" spellcheck="false" />
      </div>
    </div>

    <div class="ach-list" id="achievements-list">
      ${renderAchievementsList(data, state)}
    </div>
  </div>`
}
