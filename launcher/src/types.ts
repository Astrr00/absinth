export type Values = Record<string, string>
export type Language =
  | 'auto'
  | 'ar'
  | 'en'
  | 'zh-CN'
  | 'zh-TW'
  | 'es'
  | 'pt-BR'
  | 'fr'
  | 'de'
  | 'ru'
  | 'it'
  | 'pl'
  | 'tr'
  | 'ko'
export type Tab = 'Play' | 'Achievements' | 'Photos' | 'Coop' | 'Setup' | 'Settings' | 'Mods' | 'Runtimes' | 'Console'
export type CoopMode = 'off' | 'host' | 'join' | 'loopback'
export type CoopPingErrorCode =
  | 'invalid_address'
  | 'invalid_port'
  | 'dns_failed'
  | 'socket_error'
  | 'timeout'
  | 'internal'

export interface CoopPingResult {
  reachable: boolean
  rttMs: number | null
  resolvedAddr: string | null
  error: string | null
  errorCode?: CoopPingErrorCode | null
}

export interface CoopFirewallResult {
  allowed: boolean
  cancelled: boolean
  ruleName: string
  port: number
  error: string | null
}
export type ProcessKind = 'play' | 'shaders' | 'profile'
export type SettingsTab = 'graphics' | 'upscaling' | 'keybinds' | 'game' | 'advanced'
export type SprintMode = 'click' | 'hold' | 'tap' | 'holda'
export type PromptStyle = 'auto' | 'keys' | 'xbox' | 'playstation'
export type AutoCenterMode = 'auto' | 'off' | 'on'
export type LogFilter = 'all' | 'game' | 'shaders'
export type LogSeverity = 'info' | 'warn' | 'error'
export type LaunchPreset = 'standard' | 'coop' | 'photo'
export type PresetId = 'ember' | 'obsidian' | 'paper' | 'zinc' | 'chalk' | 'ink'
export type BackendPresetId = 'ember' | 'obsidian' | 'paper' | 'zinc' | 'chalk'

export interface Paths {
  gameDir: string
  larpExe: string
  dataDir: string
  cacheDir: string
  bindings: string
  shaderReplace: string
  modsDir: string
}

export interface LaunchOptions {
  console: string
  resolution: string
  skipIntro: boolean
  streamBudget: number | null
  cardBudget: number | null
  keptMipsMb: number | null
  ultimateEdition: boolean
  viceCityPack: boolean
  dlssPreset: string
  dlssInt8: string
  rt: string
  autoMipBias: boolean
  mipBias: number | null
  anisotropy: 'default' | '2' | '4' | '8' | '16'
  frameGenerationUi: boolean
  subrenderWorkers: number
  lazyPipelines: boolean
  prepareMode: 'full' | 'balanced' | 'fast'
  perfOverlay: boolean
  perfOverlayPos: 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right'
  perfOverlayOpacity: number
  perfOverlayLoc: 'off' | 'district' | 'coords'
  hidePipelineBanner: boolean
  autoMinimize: boolean
  recordingAlias: boolean
  gameLanguage: string
  monitor: string
  ultrawide: boolean
  photoExport: boolean
  disableNativeMods: boolean
  asyncCompute: boolean
  weatherFix: boolean
  rainFix: boolean
  discordRpc: boolean
  gpuCrashDiagnostics: boolean
  dsInput: 'auto' | 'native' | 'sdl'
  dsTriggers: boolean
  dsTriggerStrength: string
  dsLightbar: string
  dsHaptics: boolean
  dstorageCacheGb: number | null
  useMfgUnlocker: boolean
  mfgUnlocker: string
  playAfterShaders: boolean
  achievementSound: boolean
  coopMode: CoopMode
  coopAddr: string
  coopPort: number
  coopName: string
  coopSyncWorld: boolean
  coopHud: boolean
  autoSaveBackup: boolean
  autoSaveBackupKeep: number
  activeGraphicsProfile?: string | null
  /** Settings -> Advanced -> Environment variables, one KEY=VALUE line each, comments kept. */
  customEnv: string[]
}

export interface Theme {
  preset: string
  colors: Values
}

export interface WindowState {
  maximized: boolean
}

export interface Config {
  paths: Paths
  launch: LaunchOptions
  theme: Theme
  language: Language
  window: WindowState
}

export interface Definition {
  key: string
  label: string
  description: string
  choices: string[]
  defaultDetail: string | null
  advanced: boolean
  launchOnly: boolean
}

export interface Bootstrap {
  appVersion: string
  systemLanguage: string | null
  config: Config
  configPath: string
  defaultLaunch: LaunchOptions
  singleKeyActions: string[]
  definitions: Definition[]
  notice: string | null
  autoPlay: boolean
  autoPlayMode?: LaunchPreset | null
}

export interface UpdateInfo {
  currentVersion: string
  latestVersion: string
  updateAvailable: boolean
  releaseName: string
  releaseUrl: string
  notes: string
  assetUrl: string | null
  assetSize: number | null
  checksumsUrl: string | null
  source?: string
}

export interface UpdateProgress {
  stage: string
  message: string
  bytes: number
  total: number | null
}

/** The primary display, where the game opens (`hardware::DisplayInfo`). */
export interface DisplayInfo {
  name: string
  width: number
  height: number
  refreshHz: number
  /** Highest progressive refresh rate at the current resolution, never below `refreshHz`. */
  maxRefreshHz: number
}

export interface Hardware {
  gpu: string | null
  vendorId: number | null
  vramBytes: number | null
  logicalCores: number
  os: string
  /** Null when Windows does not report it (remote session, no real refresh rate) and off Windows. */
  display: DisplayInfo | null
}

export interface ProcessStatus {
  kind: ProcessKind
  active: boolean
  message: string
  done: number | null
  total: number | null
  failed: boolean
  cancelled: boolean
  startupError: 'agility' | 'gameBuild' | 'enhancedBarriers' | { d3d12: number } | null
}

export interface LogLine {
  source: string
  text: string
  level?: LogSeverity
}

export interface StoredLogLine extends LogLine {
  category: 'game' | 'shaders'
  timestamp: string
}

export interface Package {
  id: string
  title: string
  detail: string
  folder: string
  status: 'Verified' | 'Installed' | 'Missing'
  missing: string[]
  mismatched: string[]
}

export interface RuntimeProgress {
  id: string
  message: string
  bytes: number
  total: number | null
}

export interface PathCheckState {
  state: 'ok' | 'missing' | 'optional' | 'error'
  detail: string
}

export interface LiveTelemetry {
  startedAt: number | null
  fps: number | null
  frameMs: number | null
  hasIntervalTotal?: boolean
}

export interface Bindings {
  /** bindings.ini `Enabled`; false when the user turned VODKA's mouse & keyboard off (e.g. for TrueKeys). Not editable in the UI, only round-tripped. */
  enabled: boolean
  sensitivity: number
  nativeAim: boolean
  aimSensitivity: number
  invertY: boolean
  menuMouse: boolean
  prompts: PromptStyle
  keyboardDriving: boolean
  vehicleAutoCenter: AutoCenterMode
  nativeActions: boolean
  aircraftBumperYaw: boolean
  autoPadLayout: boolean
  wheelWeaponSwitch: boolean
  sprintMode: SprintMode
  keys: Record<string, string[]>
}

export interface BindingsPayload {
  source: { path: string; digest: string | null }
  bindings: Bindings | null
  error: string | null
}

export interface SetupCheck {
  id: string
  title: string
  status: 'ok' | 'warn' | 'bad' | 'info'
  detail: string
  fix?: string | null
  admin: boolean
  reboot: boolean
}

export interface SaveSource {
  dataDir: string
  label: string
  slots: number
  newest: number
}

export type AchievementTier = 'platinum' | 'gold' | 'silver' | 'bronze'
export type AchievementFilter = 'all' | 'unlocked' | 'progress' | 'locked'

export interface AchievementItem {
  index: number
  xboxId: number
  maxProgress: number
  gamerscore: number
  tier: AchievementTier
  secret: boolean
  titleEn: string
  descEn: string
  titleDe: string
  descDe: string
  progress: number
  percent: number
  unlocked: boolean
  unlockedAt: number | null
}

export interface AchievementsPayload {
  unlockedCount: number
  totalCount: number
  earnedGamerscore: number
  totalGamerscore: number
  items: AchievementItem[]
}

export interface MonitorInfo {
  deviceName: string
  friendlyName: string
  width: number
  height: number
  refreshHz: number
  isPrimary: boolean
}

export interface VramApp {
  pid: number
  name: string
  vramMb: number
  canClose: boolean
}

export interface VramUsage {
  totalUsedMb: number
  apps: VramApp[]
}

export interface CloseAppResult {
  closed: boolean
  message: string
}

export interface PlaytimeStats {
  totalSecs: number
  sessionCount: number
  lastPlayedAt: number | null
  lastSessionSecs: number
}

export interface SaveProfileInfo {
  id: string
  name: string
  createdAt: number
  lastUsedAt: number
  saveCount: number
}

export interface SaveProfilesList {
  activeId: string
  profiles: SaveProfileInfo[]
}

export interface PhotosFolderInfo {
  path: string
  count: number
}

export interface ShortcutResult {
  path: string
}

export type PhotoFilter = 'all' | 'favorites'

export interface PhotoItem {
  fileName: string
  sizeBytes: number
  width: number | null
  height: number | null
  modifiedAt: number
  createdAt: number | null
  district?: string | null
  favorite?: boolean
}

export interface PhotosPayload {
  folder: string
  photos: PhotoItem[]
}

export interface ConfigBackupSummary {
  destination: string
  includedPaths: boolean
  includedSettingsIni: boolean
  includedBindingsIni: boolean
}

export interface ConfigRestoreResult {
  config: Config
  restoredConfig: boolean
  restoredSettingsIni: boolean
  restoredBindingsIni: boolean
  restoredCount: number
  backupsCreated: number
}

export interface SessionSettingsSnapshot {
  console: string
  resolution: string
  ultrawide: boolean
  upscaler: string
  upscalerMode: string
  frameGeneration: string
  displaySync: string
  textureDetail: string
  profileName: string | null
}

export interface SessionSample {
  tSec: number
  fps: number
  frameMs: number
  vramMb: number | null
}

export interface SessionRecord {
  id: string
  pid: number
  startedAt: number
  endedAt: number
  durationSecs: number
  frames: number
  avgFps: number
  avgFrameMs: number | null
  low1Fps: number | null
  low01Fps: number | null
  p95Ms: number | null
  p95Fps: number | null
  p99Ms: number | null
  p99Fps: number | null
  hitchCount: number
  vramPeakMb: number | null
  settings: SessionSettingsSnapshot
  timeline?: SessionSample[]
}

export interface AutoSaveBackupInfo {
  fileName: string
  createdAt: number
  sizeBytes: number
  fileCount: number
}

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

export interface ModConflict {
  fileName: string
  kind: string
  locations: string[]
}

export interface ModInstallReport {
  installed: string[]
  overwritten: string[]
  skipped: string[]
  targetDir: string
}

export interface ModProfile {
  id: string
  name: string
  builtin: boolean
  disableNativeMods: boolean
  viseEnabled: boolean
  disabledMods: string[]
  disabledVisePlugins: string[]
  disabledViseScripts: string[]
}

export interface ModProfileApplyResult {
  profileName: string
  disableNativeMods: boolean
  changedCount: number
}

export interface ProfileLaunchOverrides {
  console?: string | null
  resolution?: string | null
  ultrawide?: boolean | null
  anisotropy?: string | null
  dlssPreset?: string | null
  dlssInt8?: string | null
  autoMipBias?: boolean | null
  mipBias?: number | null
  useMfgUnlocker?: boolean | null
  frameGenerationUi?: boolean | null
  asyncCompute?: boolean | null
}

export interface GraphicsProfile {
  id: string
  name: string
  builtin: boolean
  createdAt: number | null
  launch: ProfileLaunchOverrides
  settings: Values
}

export interface AppliedGraphicsProfile {
  profileId: string
  profileName: string
  launch: LaunchOptions
  settings: Values
}
