import { icons } from './controls'
import { getLanguage, t } from './i18n'
import type { PhotoFilter, PhotoItem, PhotosPayload } from './types'
import { esc } from './ui'

export interface PhotoCacheEntry {
  key: string
  url: string
  blob: Blob
}

export interface PhotosViewState {
  payload: PhotosPayload | null
  loading: boolean
  busyFile: string | null
  busyBatch?: boolean
  confirmDelete: string | null
  confirmBatchDelete?: boolean
  lightboxFile: string | null
  urls: ReadonlyMap<string, string>
  photoExportEnabled: boolean
  filter?: PhotoFilter
  districtFilter?: string
  selectMode?: boolean
  selected?: ReadonlySet<string>
}

export function getPhotoDistricts(photos: readonly PhotoItem[]): string[] {
  const seen = new Set<string>()
  for (const item of photos) {
    const d = item.district?.trim()
    if (d) seen.add(d)
  }
  return [...seen].sort((a, b) => a.localeCompare(b))
}

export function filterPhotos(
  photos: readonly PhotoItem[],
  filter: PhotoFilter = 'all',
  districtFilter = '',
): PhotoItem[] {
  const district = districtFilter.trim()
  return photos.filter(item => {
    if (filter === 'favorites' && !item.favorite) return false
    if (district && item.district?.trim() !== district) return false
    return true
  })
}

export function photoMimeType(fileName: string): string {
  const ext = fileName.split('.').pop()?.toLowerCase() ?? ''
  if (ext === 'png') return 'image/png'
  if (ext === 'webp') return 'image/webp'
  if (ext === 'bmp') return 'image/bmp'
  return 'image/jpeg'
}

export function photoCacheKey(folder: string, item: PhotoItem): string {
  return `${folder}\0${item.fileName}\0${item.modifiedAt}\0${item.sizeBytes}`
}

export function revokeStalePhotoUrls(cache: Map<string, PhotoCacheEntry>, payload: PhotosPayload | null): void {
  if (!payload) {
    clearAllPhotoUrls(cache)
    return
  }
  const expected = new Map<string, string>()
  for (const item of payload.photos) {
    expected.set(item.fileName, photoCacheKey(payload.folder, item))
  }
  for (const [fileName, entry] of cache.entries()) {
    if (expected.get(fileName) !== entry.key) {
      URL.revokeObjectURL(entry.url)
      cache.delete(fileName)
    }
  }
}

export function clearAllPhotoUrls(cache: Map<string, PhotoCacheEntry>): void {
  for (const entry of cache.values()) {
    URL.revokeObjectURL(entry.url)
  }
  cache.clear()
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 ** 2) return t('{0} MiB', (bytes / 1024 ** 2).toFixed(1).replace(/\.0$/, ''))
  if (bytes >= 1024) return t('{0} KiB', Math.round(bytes / 1024))
  return t('{0} B', bytes)
}

function formatDate(unixSecs: number, lang: string): string {
  if (!unixSecs) return ''
  try {
    return new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(unixSecs * 1000))
  } catch {
    return new Date(unixSecs * 1000).toLocaleString()
  }
}

function tx(source: string, ...args: (string | number)[]): string {
  return esc(t(source, ...args))
}

function renderResolution(item: PhotoItem): string {
  if (!item.width || !item.height) return ''
  return `<span class="photo-res-badge" dir="ltr">${item.width}×${item.height}</span>`
}

function renderDistrictChip(district: string | null | undefined): string {
  const clean = district?.trim()
  if (!clean) return ''
  return `<span class="photo-district-chip" title="${esc(clean)}">${icons.pin}<span>${esc(clean)}</span></span>`
}

function toPngBlob(blob: Blob): Promise<Blob> {
  if (blob.type === 'image/png') return Promise.resolve(blob)
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(blob)
    const img = new Image()
    img.onload = () => {
      try {
        const canvas = document.createElement('canvas')
        canvas.width = img.naturalWidth
        canvas.height = img.naturalHeight
        const ctx = canvas.getContext('2d')
        if (!ctx) {
          URL.revokeObjectURL(url)
          reject(new Error('Canvas 2D context unavailable'))
          return
        }
        ctx.drawImage(img, 0, 0)
        canvas.toBlob(png => {
          URL.revokeObjectURL(url)
          if (png) resolve(png)
          else reject(new Error('PNG encoding failed'))
        }, 'image/png')
      } catch (err) {
        URL.revokeObjectURL(url)
        reject(err)
      }
    }
    img.onerror = () => {
      URL.revokeObjectURL(url)
      reject(new Error('Image decode failed'))
    }
    img.src = url
  })
}

export async function copyPhotoToClipboard(
  fileName: string,
  blob: Blob | undefined,
  fallbackCopy: (fileName: string) => Promise<void>,
): Promise<void> {
  if (blob && typeof navigator !== 'undefined' && navigator.clipboard?.write && typeof ClipboardItem !== 'undefined') {
    try {
      // Pass a Promise<Blob> directly to ClipboardItem synchronously inside the click gesture
      // so WebView2 transient user activation is preserved while encoding PNG.
      const item = new ClipboardItem({ 'image/png': toPngBlob(blob) })
      await navigator.clipboard.write([item])
      return
    } catch {
      // Fall back to Win32 CF_HDROP clipboard copy via Tauri backend.
    }
  }
  await fallbackCopy(fileName)
}

function renderPhotoCard(item: PhotoItem, state: PhotosViewState, lang: string): string {
  const url = state.urls.get(item.fileName)
  const confirming = state.confirmDelete === item.fileName
  const busy = state.busyFile === item.fileName || !!state.busyBatch
  const selectMode = !!state.selectMode
  const isSelected = selectMode && !!state.selected?.has(item.fileName)
  const isFav = !!item.favorite
  const dateText = formatDate(item.modifiedAt, lang)
  const sizeText = formatBytes(item.sizeBytes)
  const favLabel = isFav ? tx('Remove {0} from favorites', item.fileName) : tx('Add {0} to favorites', item.fileName)
  const favTitle = isFav ? tx('Remove from favorites') : tx('Add to favorites')

  return `
    <article class="photo-card${confirming ? ' is-confirming' : ''}${isSelected ? ' is-selected' : ''}${isFav ? ' is-favorite' : ''}" data-photo-card="${esc(item.fileName)}">
      <div class="photo-thumb-wrap">
        <button type="button" class="photo-thumb-btn" ${
          selectMode
            ? `data-photo-select="${esc(item.fileName)}" aria-pressed="${isSelected}" aria-label="${tx('Select {0}', item.fileName)}"`
            : `data-photo-open="${esc(item.fileName)}" aria-label="${tx('View {0}', item.fileName)}"`
        }>
          ${
            url
              ? `<img class="photo-thumb-img" data-photo-img="${esc(item.fileName)}" src="${esc(url)}" alt="${esc(item.fileName)}" loading="lazy">`
              : `<div class="photo-thumb-placeholder" data-photo-placeholder="${esc(item.fileName)}">${icons.photos}</div>`
          }
          ${renderResolution(item)}
        </button>
        ${
          selectMode
            ? `<label class="photo-select-badge">
                <input type="checkbox" class="photo-select-check" data-photo-select-check="${esc(item.fileName)}"${isSelected ? ' checked' : ''}${busy ? ' disabled' : ''} aria-label="${tx('Select {0}', item.fileName)}">
              </label>`
            : ''
        }
        <button type="button" class="photo-fav-btn${isFav ? ' is-favorite' : ''}" data-photo-favorite="${esc(item.fileName)}"
          aria-pressed="${isFav}" aria-label="${favLabel}" title="${favTitle}"${busy ? ' disabled' : ''}>
          ${isFav ? icons.starFilled : icons.star}
        </button>
      </div>
      <div class="photo-card-body">
        <div class="photo-name" title="${esc(item.fileName)}">${esc(item.fileName)}</div>
        ${item.district?.trim() ? `<div class="photo-district-row">${renderDistrictChip(item.district)}</div>` : ''}
        <div class="photo-meta">
          ${dateText ? `<span>${esc(dateText)}</span>` : ''}
          <span class="photo-size" dir="ltr">${esc(sizeText)}</span>
        </div>
        <div class="photo-card-actions">
          ${
            confirming
              ? `<button type="button" class="btn sm danger" data-photo-confirm-delete="${esc(item.fileName)}"${busy ? ' disabled' : ''}>${tx('Confirm delete')}</button>
                 <button type="button" class="btn sm ghost" data-photo-cancel-delete="1"${busy ? ' disabled' : ''}>${tx('Cancel')}</button>`
              : `<button type="button" class="btn sm" data-photo-copy="${esc(item.fileName)}"${busy ? ' disabled' : ''}>${icons.copy}<span>${tx('Copy')}</span></button>
                 <button type="button" class="btn sm ghost photo-del-btn" data-photo-delete="${esc(item.fileName)}" title="${tx('Delete')}" aria-label="${tx('Delete {0}', item.fileName)}"${busy ? ' disabled' : ''}>${icons.trash}</button>`
          }
        </div>
      </div>
    </article>`
}

function renderLightbox(photos: PhotoItem[], state: PhotosViewState, lang: string): string {
  if (!state.lightboxFile) return ''
  const index = photos.findIndex(p => p.fileName === state.lightboxFile)
  if (index < 0) return ''
  const item = photos[index]
  const url = state.urls.get(item.fileName)
  const confirming = state.confirmDelete === item.fileName
  const busy = state.busyFile === item.fileName || !!state.busyBatch
  const isFav = !!item.favorite
  const resText = item.width && item.height ? `${item.width}×${item.height}` : ''
  const dateText = formatDate(item.modifiedAt, lang)
  const sizeText = formatBytes(item.sizeBytes)
  const favTitle = isFav ? tx('Remove from favorites') : tx('Add to favorites')

  return `
    <div class="photo-lightbox" id="photo-lightbox" role="dialog" aria-modal="true" aria-label="${tx('Photo preview')}">
      <div class="photo-lightbox-backdrop" data-action="photo-close"></div>
      <div class="photo-lightbox-shell">
        <div class="photo-lightbox-top">
          <div class="photo-lightbox-counter" dir="ltr">${index + 1} / ${photos.length}</div>
          <button type="button" class="btn sm icon-only ghost" id="photo-lightbox-close" data-action="photo-close" aria-label="${tx('Close')}">${icons.close}</button>
        </div>
        <div class="photo-lightbox-stage">
          <button type="button" class="photo-nav-btn prev" id="photo-lightbox-prev" data-action="photo-prev"
            aria-label="${tx('Previous photo')}"${photos.length <= 1 ? ' disabled' : ''}>${icons.chevronLeft}</button>
          <div class="photo-lightbox-media">
            ${
              url
                ? `<img class="photo-lightbox-img" data-photo-lightbox-img="${esc(item.fileName)}" src="${esc(url)}" alt="${esc(item.fileName)}">`
                : `<div class="photo-lightbox-loading">${icons.photos}<span>${tx('Loading photo…')}</span></div>`
            }
          </div>
          <button type="button" class="photo-nav-btn next" id="photo-lightbox-next" data-action="photo-next"
            aria-label="${tx('Next photo')}"${photos.length <= 1 ? ' disabled' : ''}>${icons.chevronRight}</button>
        </div>
        <div class="photo-lightbox-foot">
          <div class="photo-lightbox-meta">
            <strong class="photo-lightbox-name" title="${esc(item.fileName)}">${esc(item.fileName)}</strong>
            <div class="photo-lightbox-tags">
              ${renderDistrictChip(item.district)}
              ${resText ? `<span class="runtime-tag" dir="ltr">${esc(resText)}</span>` : ''}
              <span class="runtime-tag" dir="ltr">${esc(sizeText)}</span>
              ${dateText ? `<span class="photo-lightbox-date">${esc(dateText)}</span>` : ''}
            </div>
          </div>
          <div class="photo-lightbox-actions">
            ${
              confirming
                ? `<button type="button" class="btn sm danger" data-photo-confirm-delete="${esc(item.fileName)}"${busy ? ' disabled' : ''}>${tx('Confirm delete')}</button>
                   <button type="button" class="btn sm" data-photo-cancel-delete="1"${busy ? ' disabled' : ''}>${tx('Cancel')}</button>`
                : `<button type="button" class="btn sm photo-lightbox-fav${isFav ? ' is-favorite' : ''}" data-photo-favorite="${esc(item.fileName)}" aria-pressed="${isFav}" title="${favTitle}"${busy ? ' disabled' : ''}>${isFav ? icons.starFilled : icons.star}<span>${tx('Favorite')}</span></button>
                   <button type="button" class="btn sm primary" data-photo-copy="${esc(item.fileName)}"${busy ? ' disabled' : ''}>${icons.copy}<span>${tx('Copy')}</span></button>
                   <button type="button" class="btn sm" data-photo-delete="${esc(item.fileName)}"${busy ? ' disabled' : ''}>${icons.trash}<span>${tx('Delete')}</span></button>`
            }
          </div>
        </div>
      </div>
    </div>`
}

export function renderPhotos(state: PhotosViewState): string {
  const lang = getLanguage()
  const photos = state.payload?.photos ?? []
  const folder = state.payload?.folder ?? ''
  const filter: PhotoFilter = state.filter ?? 'all'
  const districtFilter = state.districtFilter ?? ''
  const selectMode = !!state.selectMode
  const selected = state.selected ?? new Set<string>()
  const busyBatch = !!state.busyBatch
  const confirmBatchDelete = !!state.confirmBatchDelete

  const districts = getPhotoDistricts(photos)
  const activeDistrict = districts.includes(districtFilter) ? districtFilter : ''
  const favoriteCount = photos.filter(p => !!p.favorite).length
  const visiblePhotos = filterPhotos(photos, filter, activeDistrict)
  const existingNames = new Set(photos.map(p => p.fileName))
  let selectedCount = 0
  for (const name of selected) {
    if (existingNames.has(name)) selectedCount++
  }
  const allVisibleSelected = visiblePhotos.length > 0 && visiblePhotos.every(p => selected.has(p.fileName))

  const countLabel =
    photos.length === 0
      ? t('No photos exported yet')
      : photos.length === 1
        ? t('1 photo')
        : t('{0} photos', photos.length.toLocaleString(lang))

  const exportBanner = !state.photoExportEnabled
    ? `
      <div class="callout" role="note">
        <div class="callout-body">
          <span class="callout-icon">${icons.info}</span>
          <p class="callout-text">${tx('In-Game Photo Export is currently off. Turn it on to automatically save Phone Camera and Photo Mode shots here.')}</p>
        </div>
        <div class="callout-actions">
          <button type="button" class="btn sm primary" data-action="photos-enable-export">${tx('Enable Photo Export')}</button>
        </div>
      </div>`
    : ''

  const filterBar = `
    <div class="photos-toolbar">
      <div class="photos-filters" role="group" aria-label="${tx('Photo Gallery')}">
        <button type="button" class="photos-filter-btn${filter === 'all' ? ' is-active' : ''}"
          data-photo-filter="all" aria-pressed="${filter === 'all'}">
          <span>${tx('All')}</span>
          <span class="photos-filter-count">${photos.length.toLocaleString(lang)}</span>
        </button>
        <button type="button" class="photos-filter-btn${filter === 'favorites' ? ' is-active' : ''}"
          data-photo-filter="favorites" aria-pressed="${filter === 'favorites'}">
          ${icons.starFilled}
          <span>${tx('Favorites')}</span>
          <span class="photos-filter-count">${favoriteCount.toLocaleString(lang)}</span>
        </button>
      </div>
      ${
        districts.length > 0
          ? `<div class="photos-district-wrap">
              ${icons.pin}
              <select class="select photos-district-select" id="photos-district-filter" data-photo-district-filter="1" aria-label="${tx('Filter by district')}">
                <option value=""${activeDistrict === '' ? ' selected' : ''}>${tx('All districts')}</option>
                ${districts
                  .map(d => `<option value="${esc(d)}"${activeDistrict === d ? ' selected' : ''}>${esc(d)}</option>`)
                  .join('')}
              </select>
            </div>`
          : ''
      }
    </div>`

  const selectionBar =
    selectMode && photos.length > 0
      ? `
        <div class="photos-selection-bar" id="photos-selection-bar" role="region" aria-label="${tx('Select')}">
          <div class="photos-selection-info">
            <span class="photos-selection-count">${tx('{0} selected', selectedCount.toLocaleString(lang))}</span>
            <button type="button" class="btn sm ghost" id="photos-select-all" data-action="photos-select-all"${allVisibleSelected || visiblePhotos.length === 0 || busyBatch ? ' disabled' : ''}>${tx('Select all')}</button>
            <button type="button" class="btn sm ghost" id="photos-select-clear" data-action="photos-select-clear"${selectedCount === 0 || busyBatch ? ' disabled' : ''}>${tx('Clear')}</button>
          </div>
          <div class="photos-selection-actions">
            <button type="button" class="btn sm primary" id="photos-export-zip" data-action="photos-export-zip"${selectedCount === 0 || busyBatch ? ' disabled' : ''}>
              ${icons.download}<span>${tx('Export ZIP ({0})', selectedCount.toLocaleString(lang))}</span>
            </button>
            ${
              confirmBatchDelete && selectedCount > 0
                ? `<button type="button" class="btn sm danger" id="photos-batch-delete-confirm" data-action="photos-batch-delete-confirm"${busyBatch ? ' disabled' : ''}>${tx('Confirm delete ({0})', selectedCount.toLocaleString(lang))}</button>
                   <button type="button" class="btn sm ghost" id="photos-batch-delete-cancel" data-action="photos-batch-delete-cancel"${busyBatch ? ' disabled' : ''}>${tx('Cancel')}</button>`
                : `<button type="button" class="btn sm ghost photo-del-btn" id="photos-batch-delete" data-action="photos-batch-delete-ask"${selectedCount === 0 || busyBatch ? ' disabled' : ''}>
                     ${icons.trash}<span>${tx('Delete ({0})', selectedCount.toLocaleString(lang))}</span>
                   </button>`
            }
          </div>
        </div>`
      : ''

  let bodyHtml = ''
  if (state.loading && !state.payload) {
    bodyHtml = `<div class="empty-state card">${tx('Loading photos…')}</div>`
  } else if (photos.length === 0) {
    bodyHtml = `
      <div class="photos-empty card" role="status">
        <div class="photos-empty-icon">${icons.photos}</div>
        <strong>${tx('No photos in your gallery yet')}</strong>
        <p>${tx('Take pictures with the in-game Phone Camera or Photo Mode. Exported JPEG files appear here automatically.')}</p>
      </div>`
  } else if (visiblePhotos.length === 0) {
    bodyHtml = `
      <div class="photos-empty card" role="status">
        <div class="photos-empty-icon">${icons.photos}</div>
        <strong>${tx('No photos match the current filter.')}</strong>
        <button type="button" class="btn sm" data-action="photos-clear-filters">${tx('Show all photos')}</button>
      </div>`
  } else {
    bodyHtml = `<div class="photos-grid">${visiblePhotos.map(item => renderPhotoCard(item, state, lang)).join('')}</div>`
  }

  return `
    <div class="photos-page">
      <section class="runtimes-header-bar photos-header">
        <div class="runtimes-summary">
          <div class="runtimes-summary-top">
            <span class="card-title">${tx('Photo Gallery')}</span>
            <span class="readiness-pill">
              <span class="dot ${photos.length > 0 ? 'ok' : 'hollow'}"></span>
              <span>${esc(countLabel)}</span>
            </span>
          </div>
          ${folder ? `<div class="runtimes-dir"><span class="runtimes-dir-text" title="${esc(folder)}">${esc(folder)}</span></div>` : ''}
        </div>
        <div class="runtimes-top-actions">
          <button type="button" class="btn sm${selectMode ? ' primary' : ''}" id="photos-select-toggle" data-action="photos-toggle-select" aria-pressed="${selectMode}"${photos.length === 0 || busyBatch ? ' disabled' : ''}>
            ${icons.checkSquare}<span>${tx('Select')}</span>
          </button>
          <button type="button" class="btn sm" id="photos-refresh" data-action="photos-refresh"${state.loading || busyBatch ? ' disabled' : ''}>
            ${icons.refresh}<span>${tx('Refresh')}</span>
          </button>
          <button type="button" class="btn sm" data-action="open-photos-folder">
            ${icons.folder}<span>${tx('Open Folder')}</span>
          </button>
        </div>
      </section>
      ${exportBanner}
      ${filterBar}
      ${selectionBar}
      ${bodyHtml}
      ${renderLightbox(visiblePhotos.some(p => p.fileName === state.lightboxFile) ? visiblePhotos : photos, state, lang)}
    </div>`
}
