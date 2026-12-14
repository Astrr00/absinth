import { icons } from './controls'
import { t } from './i18n'
import type { CoopFirewallResult, CoopMode, CoopPingResult, LaunchOptions } from './types'
import { esc, renderSwitch } from './ui'

export interface CoopPingState {
  testing: boolean
  target: string | null
  result: CoopPingResult | null
}

export interface CoopFirewallState {
  busy: boolean
  result: CoopFirewallResult | null
}

export interface CoopViewState {
  launch: LaunchOptions
  localIp: string | null
  ready: boolean
  busy: boolean
  running: boolean
  ping?: CoopPingState
  firewall?: CoopFirewallState
}

function tx(source: string, ...args: (string | number)[]): string {
  return esc(t(source, ...args))
}

export function coopModeBadge(mode: CoopMode): string {
  switch (mode) {
    case 'host':
      return 'HOST'
    case 'join':
      return 'JOIN'
    case 'loopback':
      return 'TEST'
    default:
      return ''
  }
}

export function sanitizeCoopPort(raw: string, fallback = 27060): number {
  const n = Number.parseInt(raw.trim(), 10)
  if (!Number.isFinite(n) || n < 1 || n > 65535) return fallback
  return n
}

export function formatCoopHostEndpoint(localIp: string | null, port: number): string {
  const host = localIp?.trim() || '127.0.0.1'
  return `${host}:${port}`
}

export function formatCoopPingError(result: CoopPingResult): string {
  switch (result.errorCode) {
    case 'invalid_address':
      return t('Enter a valid host IP address or hostname.')
    case 'invalid_port':
      return t('UDP port must be between 1 and 65535.')
    case 'dns_failed':
      return t('Could not resolve host address. Check the IP or hostname.')
    case 'socket_error':
      return t('Could not open a local UDP socket for the connection test.')
    case 'timeout':
      return t('Host unreachable or timed out — check IP, port, firewall, or ensure the host game is running in Host mode.')
    default:
      return (
        result.error ||
        t('Host unreachable or timed out — check IP, port, firewall, or ensure the host game is running in Host mode.')
      )
  }
}

const MODES: { id: CoopMode; title: string; shortLabel: string; description: string }[] = [
  {
    id: 'off',
    title: 'Singleplayer',
    shortLabel: 'Default',
    description: 'Co-op stays completely inactive with zero runtime overhead.',
  },
  {
    id: 'host',
    title: 'Host Session',
    shortLabel: 'UDP Host',
    description: 'Open a direct UDP session on this PC so friends can join your IP and port.',
  },
  {
    id: 'join',
    title: 'Join Session',
    shortLabel: 'UDP Client',
    description: 'Connect directly to a friend’s host IP address and UDP port.',
  },
  {
    id: 'loopback',
    title: 'Solo Loopback Test',
    shortLabel: 'Self-Test',
    description: 'Spawns a mirrored ghost player 4 m beside you over localhost UDP so you can test solo on one PC.',
  },
]

function modeSummary(launch: LaunchOptions, localIp: string | null): string {
  switch (launch.coopMode) {
    case 'host':
      return t('Hosting on {0} (up to 8 players)', formatCoopHostEndpoint(localIp, launch.coopPort))
    case 'join': {
      const addr = launch.coopAddr.trim() || '127.0.0.1'
      return t('Joining {0}:{1}', addr, launch.coopPort)
    }
    case 'loopback':
      return t('Solo Loopback Test on UDP {0}', launch.coopPort)
    default:
      return t('Co-op is turned off')
  }
}

function playBannerSummary(launch: LaunchOptions, localIp: string | null): string {
  switch (launch.coopMode) {
    case 'host': {
      const target = localIp?.trim()
        ? formatCoopHostEndpoint(localIp, launch.coopPort)
        : `UDP ${launch.coopPort}`
      return t('Co-op active: Host Session ({0})', target)
    }
    case 'join': {
      const addr = launch.coopAddr.trim() || '127.0.0.1'
      return t('Co-op active: Join Session ({0}:{1})', addr, launch.coopPort)
    }
    case 'loopback':
      return t('Co-op active: Solo Loopback Test (UDP {0})', launch.coopPort)
    default:
      return ''
  }
}

export function renderCoopPlayBanner(
  launch: LaunchOptions,
  localIp: string | null,
  locked = false,
): string {
  if (launch.coopMode === 'off') return ''
  const summary = playBannerSummary(launch, localIp)
  return `
      <section class="coop-play-banner" id="play-coop-banner" aria-label="${tx('Co-op')}">
        <div class="coop-play-banner-info">
          <span class="coop-play-icon">${icons.coop}</span>
          <span class="coop-play-pill">${esc(coopModeBadge(launch.coopMode))}</span>
          <span class="coop-play-text">${esc(summary)}</span>
        </div>
        <div class="coop-play-actions">
          <button type="button" class="btn sm" id="play-coop-configure" data-action="coop-open-tab">
            ${icons.settings}<span>${tx('Configure')}</span>
          </button>
          <button type="button" class="btn sm ghost" id="play-coop-turn-off" data-action="coop-turn-off"${locked ? ' disabled' : ''}>
            ${icons.close}<span>${tx('Turn off')}</span>
          </button>
        </div>
      </section>`
}

function renderFirewallStatus(firewall: CoopFirewallState | undefined, port: number): string {
  const result = firewall?.result
  if (!result || result.port !== port) return ''
  if (result.allowed) {
    return `<div class="coop-inline-badge is-ok" id="coop-firewall-status" role="status">${icons.check}<span>${tx('Firewall rule ready (UDP {0})', result.port)}</span></div>`
  }
  if (result.cancelled) {
    return `<div class="coop-inline-badge is-warn" id="coop-firewall-status" role="status">${icons.info}<span>${tx('Firewall approval was canceled.')}</span></div>`
  }
  return `<div class="coop-inline-badge is-warn" id="coop-firewall-status" role="status">${icons.info}<span>${tx('Could not add Windows Firewall rule for UDP {0}.', result.port)}</span></div>`
}

function renderPingStatus(ping: CoopPingState | undefined, addr: string, port: number): string {
  const target = `${addr}:${port}`
  if (ping?.testing) {
    return `<div class="coop-inline-badge is-testing" id="coop-ping-status" role="status">${icons.refresh}<span>${tx('Testing {0}:{1}…', addr, port)}</span></div>`
  }
  const result = ping?.result
  if (result && (!ping?.target || ping.target === target)) {
    if (result.reachable) {
      return `<div class="coop-inline-badge is-ok" id="coop-ping-status" role="status">${icons.check}<span>${tx('Host reachable · {0} ms', result.rttMs ?? 0)}</span></div>`
    }
    return `<div class="coop-inline-badge is-warn" id="coop-ping-status" role="status">${icons.info}<span>${esc(formatCoopPingError(result))}</span></div>`
  }
  return `<div class="coop-row-desc">${tx('Send a UDP ping to verify the host is reachable before launching.')}</div>`
}

export function renderCoop(state: CoopViewState): string {
  const { launch, localIp, ready, busy, running, ping, firewall } = state
  const mode = launch.coopMode
  const active = mode !== 'off'
  const endpoint = formatCoopHostEndpoint(localIp, launch.coopPort)
  const locked = busy || running
  const joinAddr = launch.coopAddr.trim() || '127.0.0.1'
  const fwBusy = Boolean(firewall?.busy)
  const pingTesting = Boolean(ping?.testing)

  return `
    <div class="coop-page">
      <section class="coop-banner" aria-label="${tx('Free-Roam Co-op (Beta)')}">
        <div class="coop-banner-head">
          <div class="coop-banner-title">
            <span class="coop-icon">${icons.coop}</span>
            <h2>${tx('Free-Roam Co-op')}</h2>
            <span class="coop-beta-pill">BETA</span>
          </div>
          <span class="coop-status-chip${active ? ' is-active' : ''}">${esc(modeSummary(launch, localIp))}</span>
        </div>
        <p class="coop-banner-copy">
          ${tx('Sync players, vehicles, time and weather with up to 8 players over direct UDP (LAN or VPN). Xbox Live and Rockstar servers stay blocked.')}
        </p>
        <p class="coop-banner-note">
          ${tx('Experimental Stage-1 build for retail 1.0.2.1. Try Solo Loopback Test on a backup save first.')}
        </p>
      </section>

      <section class="coop-section" aria-label="${tx('Session mode')}">
        <div class="coop-section-head">
          <h3 class="section-title">${tx('Session mode')}</h3>
        </div>
        <div class="coop-modes" role="radiogroup" aria-label="${tx('Session mode')}">
          ${MODES.map(item => {
            const selected = item.id === mode
            return `
              <button type="button" class="coop-mode-card${selected ? ' is-selected' : ''}"
                role="radio" aria-checked="${selected}" data-coop-mode="${item.id}"${locked ? ' disabled' : ''}>
                <div class="coop-mode-top">
                  <span class="coop-mode-name">${tx(item.title)}</span>
                  <span class="coop-mode-tag">${tx(item.shortLabel)}</span>
                </div>
                <p class="coop-mode-desc">${tx(item.description)}</p>
              </button>`
          }).join('')}
        </div>
      </section>

      ${
        active
          ? `
        <section class="coop-section coop-config" aria-label="${tx('Session settings')}">
          <div class="coop-section-head">
            <h3 class="section-title">${tx('Session settings')}</h3>
          </div>
          <div class="coop-rows">
            ${
              mode === 'host'
                ? `
              <div class="coop-row">
                <div class="coop-row-copy">
                  <div class="coop-row-label">${tx('Your LAN address')}</div>
                  <div class="coop-row-desc">${tx('Share this address on your local network, or use a mesh VPN (Tailscale / ZeroTier) over the internet.')}</div>
                  ${renderFirewallStatus(firewall, launch.coopPort)}
                </div>
                <div class="coop-row-control coop-endpoint-box">
                  <code class="coop-endpoint" dir="ltr">${esc(endpoint)}</code>
                  <button type="button" class="btn sm" data-action="coop-copy-endpoint" data-endpoint="${esc(endpoint)}">
                    ${icons.copy}<span>${tx('Copy')}</span>
                  </button>
                  <button type="button" class="btn sm" id="coop-firewall-btn" data-action="coop-allow-firewall"${locked || fwBusy ? ' disabled' : ''}>
                    ${icons.shieldCheck}<span>${fwBusy ? tx('Adding rule…') : tx('Allow in Firewall')}</span>
                  </button>
                </div>
              </div>`
                : ''
            }

            ${
              mode === 'join'
                ? `
              <div class="coop-row">
                <div class="coop-row-copy">
                  <label class="coop-row-label" for="coop-addr-input">${tx('Host IP address')}</label>
                  <div class="coop-row-desc">${tx('IPv4 address or hostname of the friend hosting the session.')}</div>
                </div>
                <div class="coop-row-control">
                  <input type="text" class="input coop-input" id="coop-addr-input" dir="ltr"
                    maxlength="128" autocomplete="off" spellcheck="false" placeholder="192.168.1.50"
                    data-coop-field="coopAddr" value="${esc(launch.coopAddr)}"${locked ? ' disabled' : ''}>
                </div>
              </div>`
                : ''
            }

            <div class="coop-row">
              <div class="coop-row-copy">
                <label class="coop-row-label" for="coop-port-input">${tx('UDP port')}</label>
                <div class="coop-row-desc">${tx('Both host and joining players must use the same UDP port (default 27060).')}</div>
              </div>
              <div class="coop-row-control">
                <input type="number" class="input coop-input coop-port" id="coop-port-input" dir="ltr"
                  min="1" max="65535" step="1" data-coop-field="coopPort"
                  value="${launch.coopPort}"${locked ? ' disabled' : ''}>
              </div>
            </div>

            ${
              mode === 'join'
                ? `
              <div class="coop-row coop-test-row">
                <div class="coop-row-copy">
                  <div class="coop-row-label">${tx('Connection test')}</div>
                  ${renderPingStatus(ping, joinAddr, launch.coopPort)}
                </div>
                <div class="coop-row-control">
                  <button type="button" class="btn sm" id="coop-ping-btn" data-action="coop-test-connection"${locked || pingTesting ? ' disabled' : ''}>
                    ${icons.refresh}<span>${pingTesting ? tx('Testing…') : tx('Test Connection')}</span>
                  </button>
                </div>
              </div>`
                : ''
            }

            <div class="coop-row">
              <div class="coop-row-copy">
                <label class="coop-row-label" for="coop-name-input">${tx('Player name')}</label>
                <div class="coop-row-desc">${tx('Shown to other players in the in-game Co-op HUD (up to 24 characters).')}</div>
              </div>
              <div class="coop-row-control">
                <input type="text" class="input coop-input" id="coop-name-input"
                  maxlength="24" autocomplete="off" placeholder="${tx('Player')}"
                  data-coop-field="coopName" value="${esc(launch.coopName)}"${locked ? ' disabled' : ''}>
              </div>
            </div>

            <div class="coop-row">
              <div class="coop-row-copy">
                <div class="coop-row-label">${tx('Sync time & weather')}</div>
                <div class="coop-row-desc">${tx('Keep game clock and weather aligned with the host session.')}</div>
              </div>
              <div class="coop-row-control">
                ${renderSwitch('option', 'coopSyncWorld', 'Sync time & weather', launch.coopSyncWorld, locked)}
              </div>
            </div>

            <div class="coop-row">
              <div class="coop-row-copy">
                <div class="coop-row-label">${tx('In-game Co-op HUD')}</div>
                <div class="coop-row-desc">${tx('Show connected players, distance and ping in a compact corner overlay.')}</div>
              </div>
              <div class="coop-row-control">
                ${renderSwitch('option', 'coopHud', 'In-game Co-op HUD', launch.coopHud, locked)}
              </div>
            </div>
          </div>
        </section>`
          : ''
      }

      <section class="coop-launch-bar">
        <div class="coop-launch-copy">
          <strong>${active ? tx('Ready for Co-op') : tx('Singleplayer active')}</strong>
          <span>${
            active
              ? tx('After loading into free-roam, Co-op connects automatically within ~2 seconds.')
              : tx('Choose Host, Join, or Solo Loopback Test above to enable Co-op on the next launch.')
          }</span>
        </div>
        <button type="button" class="btn primary" data-action="hero-play"${!ready || locked ? ' disabled' : ''}>
          ${icons.play}<span>${active ? tx('Play Co-op') : tx('Play')}</span>
        </button>
      </section>
    </div>`
}
