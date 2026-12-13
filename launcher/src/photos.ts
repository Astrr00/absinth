import { icons } from './controls'
import { getLanguage, t } from './i18n'
import type { PhotoItem, PhotosPayload } from './types'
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
  confirmDelete: string | null
  lightboxFile: string | null
  urls: ReadonlyMap<string, string>
  photoExportEnabled: boolean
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
  const busy = state.busyFile === item.fileName
  const dateText = formatDate(item.modifiedAt, lang)
  const sizeText = formatBytes(item.sizeBytes)

  return `
    <article class="photo-card${confirming ? ' is-confirming' : ''}" data-photo-card="${esc(item.fileName)}">
      <button type="button" class="photo-thumb-btn" data-photo-open="${esc(item.fileName)}" aria-label="${tx('View {0}', item.fileName)}">
        ${
          url
            ? `<img class="photo-thumb-img" data-photo-img="${esc(item.fileName)}" src="${esc(url)}" alt="${esc(item.fileName)}" loading="lazy">`
            : `<div class="photo-thumb-placeholder" data-photo-placeholder="${esc(item.fileName)}">${icons.photos}</div>`
        }
        ${renderResolution(item)}
      </button>
      <div class="photo-card-body">
        <div class="photo-name" title="${esc(item.fileName)}">${esc(item.fileName)}</div>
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
  const busy = state.busyFile === item.fileName
  const resText = item.width && item.height ? `${item.width}×${item.height}` : ''
  const dateText = formatDate(item.modifiedAt, lang)
  const sizeText = formatBytes(item.sizeBytes)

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
                : `<button type="button" class="btn sm primary" data-photo-copy="${esc(item.fileName)}"${busy ? ' disabled' : ''}>${icons.copy}<span>${tx('Copy')}</span></button>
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
  } else {
    bodyHtml = `<div class="photos-grid">${photos.map(item => renderPhotoCard(item, state, lang)).join('')}</div>`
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
          <button type="button" class="btn sm" id="photos-refresh" data-action="photos-refresh"${state.loading ? ' disabled' : ''}>
            ${icons.refresh}<span>${tx('Refresh')}</span>
          </button>
          <button type="button" class="btn sm" data-action="open-photos-folder">
            ${icons.folder}<span>${tx('Open Folder')}</span>
          </button>
        </div>
      </section>
      ${exportBanner}
      ${bodyHtml}
      ${renderLightbox(photos, state, lang)}
    </div>`
}
