/** The vault sidecar's data, as modules/vault/src sends it. */

export interface TemplateField {
  name: string
  secret: boolean
}

export interface TemplateInfo {
  id: number
  name: string
  fields: TemplateField[]
}

export interface FolderInfo {
  id: number
  parent_id: number | null
  name: string
}

/** What sort of thing an entry is, read from its fields (modules/vault/src/entries.rs `Kind`). */
export type EntryKind = 'login' | 'card' | 'identity' | 'note' | 'ssh' | 'other'

/** A payment card's face: at most the last four digits, never the number, expiry or CVC. */
export interface CardFace {
  last4: string | null
  brand: string | null
  holder: string | null
}

/** What the list and the search get: never a secret. */
export interface EntrySummary {
  id: number
  folder_id: number
  title: string
  template_id: number | null
  favorite: boolean
  last_used: number | null
  updated: number | null
  username: string | null
  url: string | null
  tags: string[]
  /** Whether there is a password to copy; the list never carries it. */
  has_password: boolean
  /** A secure note: nothing but its text. */
  note: boolean
  /** No longer decrypts: it can only be thrown away. */
  damaged: boolean
  /** An SSH key: private key, public key and fingerprint. */
  ssh: boolean
  kind: EntryKind
  card?: CardFace
}

export interface TrashedEntry {
  id: number
  title: string
  deleted_at: number
}

export interface Structure {
  folders: FolderInfo[]
  entries: EntrySummary[]
  trash: TrashedEntry[]
}

export interface Field {
  name: string
  value: string
  secret: boolean
  /** When a secret value last changed, unix seconds. */
  changed?: number
}

export interface EntryDetail {
  id: number
  folder_id: number
  title: string
  template_id: number | null
  favorite: boolean
  created: number | null
  updated: number | null
  deleted_at: number | null
  /** How many old values the history holds. */
  history: number
  attachments: AttachmentInfo[]
  fields: Field[]
  notes: string
  tags: string[]
  /** Secret fields with a value, sent blank: `reveal` hands each one out, counted by the vault's theft guard. */
  hidden: string[]
  /** A secure note's text, sent blank the same way. */
  notes_hidden: boolean
  note: boolean
  ssh: boolean
}

/** One line of the access log, as modules/vault/src/access.rs sends it. */
export interface LogItem {
  at: number
  action: 'show' | 'copy' | 'edit' | 'history' | 'fill' | 'file' | 'unlock' | 'wrong_pin' | 'wrong_code' | 'export' | 'backup' | 'alarm' | 'sign'
  source: 'app' | 'quick' | 'extension' | 'agent'
  entry_id: number | null
  title?: string | null
  field?: string | null
}

/** What the theft guard saw when it locked the vault. */
export interface Alarm {
  at: number
  source: LogItem['source']
  taken: LogItem[]
}

export interface AttachmentInfo {
  id: number
  /** Its name no longer decrypts: it can only be removed. */
  damaged: boolean
  name: string
  size: number
  added: number
}

export interface HistoryItem {
  field: string
  value: string
  replaced_at: number
}

export interface Hit {
  entry_id: number
  entry_title: string
  field: string
  score?: number
  days?: number
  count?: number
}

export interface AuditResult {
  score: number
  checked: number
  weak: Hit[]
  reused: { entries: Hit[] }[]
  common: Hit[]
  old: Hit[]
  breached: Hit[]
  breaches_checked: boolean
}

export interface VaultStatus {
  initialized: boolean
  unlocked: boolean
  recovery: boolean
  /** The theft guard locked the vault and nobody has looked yet. */
  alarm: boolean
  /** 2FA is on (modules/vault/src/two_factor.rs). */
  two_factor: boolean
  /** The next unlock asks for the 2FA code: after the app started, the screen locked, the computer slept or an alarm. */
  code_needed: boolean
}

/** Turning 2FA on: shown once. `cells` holds `size`×`size` QR cells, '1' dark. */
export interface TwoFactorSetup {
  secret: string
  size: number
  cells: string
}

export interface RecoveryStatus {
  set: boolean
  created: number | null
}

export interface UnlockResult {
  status: 'success' | 'wrong_pin' | 'wrong_code' | 'code_needed' | 'locked_out' | 'key_missing'
  attempts_remaining?: number
  retry_after_secs?: number
}

/** The quick window's shortcut, as core/src-tauri/src/vault.rs reports it. */
export interface QuickStatus {
  /** What the user chose. */
  enabled: boolean
  /** Whether it works right now (another program may hold it). */
  active: boolean
  /** Wayland: the system binds `posma --quick` instead. */
  wayland: boolean
}
