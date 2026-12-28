import { useEffect, useState } from 'react'
import { createPortal } from 'react-dom'
import { invoke } from '@tauri-apps/api/core'
import { locale, t } from '../../../i18n'
import type { Field, UnlockResult } from './types'

const COPIED_EVENT = 'posma-vault-copied'

/**
 * Copies through the core, which keeps the text out of clipboard history
 * and clears it after 30 s or when the vault locks. Falls back to the
 * webview's clipboard, without either, if the core cannot reach the
 * system's clipboard.
 */
export async function copySecret(text: string): Promise<void> {
  let seconds = 0
  try {
    seconds = await invoke<number>('copy_secret', { text })
  } catch {
    await navigator.clipboard.writeText(text).catch(() => {})
  }
  window.dispatchEvent(new CustomEvent(COPIED_EVENT, { detail: seconds }))
}

/** Which part of an entry the vault hands out (modules/vault/src/entries.rs `Part`). */
export type Part = { field: string } | 'notes' | 'username' | 'password' | 'main'

/** Copies a secret straight from the vault through the core: it never passes through the page, and the vault counts it. */
export async function vaultCopy(id: number, part: Part): Promise<void> {
  const seconds = await invoke<number>('vault_copy', { id, part })
  window.dispatchEvent(new CustomEvent(COPIED_EVENT, { detail: seconds }))
}

/** "Copied — clears in 30 s", for a moment, above everything. */
export function CopyNotice() {
  const [seconds, setSeconds] = useState<number | null>(null)
  useEffect(() => {
    let timer = 0
    function shown(e: Event) {
      setSeconds((e as CustomEvent<number>).detail)
      window.clearTimeout(timer)
      timer = window.setTimeout(() => setSeconds(null), 2500)
    }
    window.addEventListener(COPIED_EVENT, shown)
    return () => {
      window.removeEventListener(COPIED_EVENT, shown)
      window.clearTimeout(timer)
    }
  }, [])
  if (seconds === null) return null
  return createPortal(
    <div className="glass" role="status" style={{ position: 'fixed', left: '50%', bottom: 24, transform: 'translateX(-50%)', zIndex: 60, padding: '10px 16px', fontSize: 13 }}>
      {seconds > 0 ? t('view.vault.copied-clears', { n: seconds }) : t('view.vault.copied')}
    </div>,
    document.body,
  )
}

export const STRENGTH_LABEL: Record<number, { label: string; chip: string }> = {
  0: { get label() { return t('view.vault.strength.0') }, chip: 'critical' },
  1: { get label() { return t('view.vault.strength.1') }, chip: 'critical' },
  2: { get label() { return t('view.vault.strength.2') }, chip: 'medium' },
  3: { get label() { return t('view.vault.strength.3') }, chip: 'low' },
  4: { get label() { return t('view.vault.strength.4') }, chip: 'low' },
}

/** Mirrors modules/vault/src/entries.rs `role_of`: which field is the login, password or address. */
export function roleOf(name: string): 'username' | 'password' | 'url' | null {
  const n = name.toLowerCase()
  if (['hasło', 'haslo', 'password'].some((k) => n.includes(k))) return 'password'
  if (n === 'url' || ['adres www', 'website', 'strona', 'uri'].some((k) => n.includes(k))) return 'url'
  if (['użytkownik', 'uzytkownik', 'username', 'login', 'e-mail', 'email', 'user'].some((k) => n.includes(k))) return 'username'
  return null
}

/** Mirrors `is_password_like`: secrets worth a strength meter (not card codes or document numbers). */
export function isPasswordLike(field: Field): boolean {
  const n = field.name.toLowerCase()
  const notPassword = ['cvc', 'cvv', 'karty', 'card', 'ważności', 'expir', 'pin', 'totp', 'pesel', 'dowod', 'dowód', 'paszport', 'passport', 'data urodzenia', 'birth', 'ssn', 'firstname', 'lastname', 'licensenumber']
  return field.secret && !notPassword.some((k) => n.includes(k))
}

export function digitsOnly(s: string): string {
  return s.replace(/\D/g, '').slice(0, 6)
}

export function formatDate(unix: number | null | undefined): string {
  if (!unix) return '—'
  return new Intl.DateTimeFormat(locale(), { dateStyle: 'medium' }).format(new Date(unix * 1000))
}

/** "https://www.github.com/login" → "github.com", for a list's second line. */
export function hostOf(url: string | null): string | null {
  if (!url) return null
  const host = url.replace(/^[a-z]+:\/\//i, '').split(/[/:?#]/)[0]
  return host.replace(/^www\./, '') || null
}

/** Lower case without accents, for a search that finds "zolw" in "Żółw". */
export function fold(text: string): string {
  return text.normalize('NFD').replace(/\p{Diacritic}/gu, '').replace(/ł/g, 'l').toLowerCase()
}

/** 6 to 128 characters of any kind (modules/vault/src/store.rs validate_pin). */
export function pinOk(pin: string): boolean {
  const length = [...pin].length
  return length >= 6 && length <= 128
}

interface InputProps {
  label: string
  value: string
  onChange: (value: string) => void
  onEnter?: () => void
  autoFocus?: boolean
}

/** Any characters; NFC, so "ą" typed on another system is the same PIN. */
export function PinInput({ label, value, onChange, onEnter, autoFocus }: InputProps) {
  return (
    <label className="form-field">
      <span>{label}</span>
      <input
        type="password"
        autoComplete="off"
        maxLength={128}
        value={value}
        onChange={(e) => onChange(e.target.value.normalize('NFC'))}
        onKeyDown={(e) => e.key === 'Enter' && onEnter?.()}
        style={{ letterSpacing: '0.2em', textAlign: 'center', fontSize: 16 }}
        autoFocus={autoFocus}
      />
    </label>
  )
}

/** The 6-digit code from the authenticator app (modules/vault/src/two_factor.rs). */
export function CodeInput({ value, onChange, onEnter, autoFocus }: Omit<InputProps, 'label'>) {
  return (
    <label className="form-field">
      <span>{t('view.vault.two-factor.code')}</span>
      <input
        type="text"
        inputMode="numeric"
        autoComplete="one-time-code"
        maxLength={6}
        value={value}
        onChange={(e) => onChange(digitsOnly(e.target.value))}
        onKeyDown={(e) => e.key === 'Enter' && onEnter?.()}
        style={{ letterSpacing: '0.4em', textAlign: 'center', fontSize: 18 }}
        autoFocus={autoFocus}
      />
    </label>
  )
}

/** What a refused unlock says; null for success and for a missing key, which each screen handles its own way. */
export function unlockError(result: UnlockResult): string | null {
  switch (result.status) {
    case 'wrong_pin':
      return t('view.vault.unlock.wrong-pin', { n: result.attempts_remaining ?? 0 })
    case 'wrong_code':
      return t('view.vault.two-factor.wrong-code', { n: result.attempts_remaining ?? 0 })
    case 'code_needed':
      return t('view.vault.two-factor.needed')
    case 'locked_out':
      return t('view.vault.unlock.locked-out', { n: result.retry_after_secs ?? 0 })
    default:
      return null
  }
}

/** A modal's title row with its close button. */
export function ModalHead({ title, onClose }: { title: string; onClose: () => void }) {
  return (
    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, marginBottom: 14 }}>
      <h3>{title}</h3>
      <button className="btn btn-ghost btn-mini" onClick={onClose}>{t('view.vault.close')}</button>
    </div>
  )
}

/** An SSH key entry's public half: the line that goes into authorized_keys. */
export function publicKeyOf(fields: Field[]): string | undefined {
  return fields.find((f) => /^(ssh-|ecdsa-|sk-)\S+ \S+/.test(f.value))?.value
}

/** The vault's answer when its theft guard locked it (modules/vault/src/access.rs ALARM). */
const ALARM = 'alarm'
/** No credential store answered on Linux (modules/vault/src/os_keychain.rs NO_KEYSTORE). */
const NO_KEYSTORE = 'no_keystore'

/** The error text of whatever a vault call threw. */
export function message(e: unknown): string {
  const text = e instanceof Error ? e.message : String(e)
  if (text === ALARM) return t('view.vault.alarm.locked')
  if (text === NO_KEYSTORE) return t('view.vault.no-keystore')
  return text
}
