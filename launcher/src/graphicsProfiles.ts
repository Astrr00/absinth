import { icons } from './controls'
import { t } from './i18n'
import type { GraphicsProfile } from './types'
import { esc } from './ui'

function tx(source: string, ...args: (string | number)[]): string {
  return esc(t(source, ...args))
}

export function graphicsProfileDisplayName(profile: GraphicsProfile): string {
  if (!profile.builtin) return profile.name
  switch (profile.name) {
    case '8 GB Smooth':
      return t('8 GB Smooth')
    case 'Max Visual Quality':
      return t('Max Visual Quality')
    case 'Balanced VRR + FG':
      return t('Balanced VRR + FG')
    default:
      return t(profile.name)
  }
}

export function renderQuickGraphicsProfiles(
  profiles: GraphicsProfile[],
  activeId: string | null | undefined,
  busy: boolean,
): string {
  if (profiles.length === 0) return ''
  return `
    <div class="gfx-quick-bar" role="group" aria-label="${tx('Graphics Profiles')}">
      <span class="gfx-quick-label">${tx('Preset')}</span>
      <div class="gfx-pill-list">
        ${profiles
          .map(p => {
            const active = p.id === activeId
            const label = graphicsProfileDisplayName(p)
            return `<button type="button" class="gfx-pill${active ? ' is-active' : ''}" data-gfx-apply="${esc(p.id)}"
              aria-pressed="${active}"${busy ? ' disabled' : ''}>${esc(label)}</button>`
          })
          .join('')}
      </div>
    </div>`
}

export function renderGraphicsProfilesSection(
  profiles: GraphicsProfile[],
  activeId: string | null | undefined,
  busy: boolean,
): string {
  const pillsHtml = profiles.length
    ? profiles
        .map(p => {
          const active = p.id === activeId
          const label = graphicsProfileDisplayName(p)
          if (p.builtin) {
            return `<button type="button" class="gfx-pill${active ? ' is-active' : ''}" data-gfx-apply="${esc(p.id)}"
              aria-pressed="${active}"${busy ? ' disabled' : ''}>
              ${active ? icons.check : ''}<span>${esc(label)}</span>
            </button>`
          }
          return `
            <span class="gfx-custom-pill${active ? ' is-active' : ''}">
              <button type="button" class="gfx-custom-apply" data-gfx-apply="${esc(p.id)}"
                aria-pressed="${active}"${busy ? ' disabled' : ''}>
                ${active ? icons.check : ''}<span>${esc(label)}</span>
              </button>
              <button type="button" class="gfx-custom-act" data-gfx-rename="${esc(p.id)}"
                title="${tx('Rename {0}', label)}" aria-label="${tx('Rename {0}', label)}"${busy ? ' disabled' : ''}>${icons.edit}</button>
              <button type="button" class="gfx-custom-act is-danger" data-gfx-delete="${esc(p.id)}"
                title="${tx('Delete {0}', label)}" aria-label="${tx('Delete {0}', label)}"${busy ? ' disabled' : ''}>${icons.trash}</button>
            </span>`
        })
        .join('')
    : `<span class="gfx-empty-note">${tx('Loading graphics profiles…')}</span>`

  return `
    <section class="gfx-profiles-card card" id="graphics-profiles-bar" aria-label="${tx('Graphics Profiles')}">
      <div class="gfx-profiles-head">
        <div class="gfx-profiles-copy">
          <h3 class="gfx-profiles-title">${tx('Graphics Profiles')}</h3>
          <p class="setting-desc">${tx('Switch presets in one click or save your current graphics and upscaling setup.')}</p>
        </div>
        <button type="button" class="btn sm primary" id="gfx-save-current" data-action="gfx-profile-save"${busy ? ' disabled' : ''}>
          ${icons.plus}<span>${tx('Save current')}</span>
        </button>
      </div>
      <div class="gfx-pill-list" role="group" aria-label="${tx('Graphics Profiles')}">
        ${pillsHtml}
      </div>
    </section>`
}
