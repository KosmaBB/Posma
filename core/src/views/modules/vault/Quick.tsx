import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { useSettings } from '../../../state/settings'
import { onVaultLocked, vaultCall, vaultStart, vaultTouch } from '../vaultApi'
import { CodeInput, copySecret, CopyNotice, fold, hostOf, message, ModalHead, PinInput, pinOk, unlockError, vaultCopy } from './common'
import type { EntrySummary, QuickStatus, Structure, UnlockResult, VaultStatus } from './types'

const SHOWN = 8
/** Long enough to read "copied", short enough not to wait for. */
const HIDE_AFTER_COPY_MS = 700
const COMMAND = 'posma --quick'

type Phase = 'loading' | 'none' | 'locked' | 'open' | 'error'

const hide = () => invoke('quick_hide').catch(() => {})

/** Favourites and recently used first; a search across title, login, address and tags. */
function pick(entries: EntrySummary[], query: string): EntrySummary[] {
  const q = fold(query.trim())
  const readable = entries.filter((e) => !e.damaged)
  const found = q ? readable.filter((e) => fold([e.title, e.username ?? '', e.url ?? '', ...e.tags].join(' ')).includes(q)) : readable
  const rank = (e: EntrySummary) => (q && fold(e.title).startsWith(q) ? 2 : 0) + (e.favorite ? 1 : 0)
  return [...found].sort((a, b) => rank(b) - rank(a) || (b.last_used ?? 0) - (a.last_used ?? 0)).slice(0, SHOWN)
}

/** What Enter copies: the password, a note's text, an SSH key's public half, else the login. */
async function copyMain(entry: EntrySummary): Promise<void> {
  if (!entry.has_password && !entry.note && !entry.ssh) return copySecret(entry.username ?? '')
  await vaultCopy(entry.id, 'main')
}

/** The whole page of the quick window: search the vault, Enter copies, Esc hides. */
export function QuickVault() {
  useSettings()
  const [phase, setPhase] = useState<Phase>('loading')
  const [entries, setEntries] = useState<EntrySummary[]>([])
  const [query, setQuery] = useState('')
  const [selected, setSelected] = useState(0)
  const [pin, setPin] = useState('')
  const [askCode, setAskCode] = useState(false)
  const [otp, setOtp] = useState('')
  const [error, setError] = useState<string | null>(null)
  const search = useRef<HTMLInputElement>(null)

  const refresh = useCallback(async () => {
    setError(null)
    try {
      await vaultStart()
      const status = await vaultCall<VaultStatus>({ cmd: 'status' })
      if (!status.initialized) return setPhase('none')
      setAskCode(status.code_needed)
      if (!status.unlocked) return setPhase('locked')
      setEntries((await vaultCall<Structure>({ cmd: 'list_structure' })).entries)
      setPhase('open')
      window.setTimeout(() => search.current?.focus(), 0)
    } catch (e) {
      setError(message(e))
      setPhase('error')
    }
  }, [])

  useEffect(() => {
    refresh()
    const shown = listen('quick-shown', () => {
      setQuery('')
      setSelected(0)
      setPin('')
      setOtp('')
      refresh()
    })
    const stopLocked = onVaultLocked(() => {
      setEntries([])
      setPhase((p) => (p === 'open' ? 'locked' : p))
    })
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && hide()
    window.addEventListener('blur', hide)
    window.addEventListener('keydown', onKey)
    return () => {
      shown.then((unlisten) => unlisten()).catch(() => {})
      stopLocked()
      window.removeEventListener('blur', hide)
      window.removeEventListener('keydown', onKey)
    }
  }, [refresh])

  const shownEntries = useMemo(() => pick(entries, query), [entries, query])

  async function unlock() {
    setError(null)
    if (!pinOk(pin)) return setError(t('view.vault.pin-length'))
    try {
      const result = await vaultCall<UnlockResult>({ cmd: 'unlock', pin, code: askCode ? otp : undefined })
      // Asked for a code it did not show yet: keep the PIN, so only the code is left to type.
      if (result.status !== 'code_needed') setPin('')
      setOtp('')
      if (result.status === 'success') return refresh()
      if (result.status === 'wrong_code' || result.status === 'code_needed') setAskCode(true)
      setError(result.status === 'key_missing' ? t('view.vault.quick.key-missing') : unlockError(result))
    } catch (e) {
      setError(message(e))
    }
  }

  async function copy(entry: EntrySummary, login: boolean) {
    try {
      await (login ? copySecret(entry.username ?? '') : copyMain(entry))
      window.setTimeout(hide, HIDE_AFTER_COPY_MS)
    } catch (e) {
      setError(message(e))
    }
  }

  function onSearchKey(e: React.KeyboardEvent) {
    vaultTouch()
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault()
      const step = e.key === 'ArrowDown' ? 1 : -1
      setSelected((i) => Math.min(Math.max(i + step, 0), Math.max(shownEntries.length - 1, 0)))
    } else if (e.key === 'Enter' && shownEntries[selected]) {
      copy(shownEntries[selected], e.shiftKey)
    }
  }

  const field = { padding: '10px 12px', background: 'var(--bg)', border: 'var(--hair) solid var(--border-strong)', borderRadius: 'var(--radius-sm)', color: 'var(--ink)', fontSize: 15, width: '100%' }

  return (
    <div style={{ height: '100vh', display: 'flex', flexDirection: 'column', gap: 12, padding: 16, background: 'var(--bg)', border: 'var(--hair) solid var(--border-strong)', overflow: 'hidden' }}>
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
        <strong style={{ fontSize: 13, letterSpacing: '0.04em' }}>POSMA · {t('view.vault.heading')}</strong>
        <button className="btn btn-ghost btn-mini" onClick={hide}>Esc</button>
      </div>

      {phase === 'none' && <div className="glass empty-state">{t('view.vault.quick.no-vault')}</div>}
      {phase === 'error' && <div className="form-warning">{error}</div>}
      {phase === 'locked' && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 320, width: '100%', alignSelf: 'center', marginTop: 24 }}>
          <PinInput label={t('view.vault.unlock.title')} value={pin} onChange={setPin} onEnter={unlock} autoFocus />
          {askCode && <CodeInput value={otp} onChange={setOtp} onEnter={unlock} />}
          {error && <div className="form-warning">{error}</div>}
          <button className="btn btn-primary" style={{ justifyContent: 'center' }} onClick={unlock}>{t('view.vault.unlock.submit')}</button>
        </div>
      )}
      {phase === 'open' && (
        <>
          <input
            ref={search}
            type="search"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value)
              setSelected(0)
            }}
            onKeyDown={onSearchKey}
            placeholder={t('view.vault.quick.search')}
            aria-label={t('view.vault.quick.search')}
            style={field}
            autoFocus
          />
          {error && <div className="form-warning">{error}</div>}
          <div className="clean-list" role="listbox" aria-label={t('view.vault.entries')} style={{ flex: 1, overflowY: 'auto' }}>
            {shownEntries.length === 0 && <div className="glass empty-state">{query ? t('view.vault.quick.none') : t('view.vault.quick.empty')}</div>}
            {shownEntries.map((e, i) => (
              <div
                key={e.id}
                role="option"
                aria-selected={i === selected}
                className="glass clean-row"
                style={{ opacity: 1, cursor: 'pointer', minHeight: 50, outline: i === selected ? 'var(--hair) solid var(--accent)' : undefined, outlineOffset: -1 }}
                onMouseEnter={() => setSelected(i)}
                onClick={() => copy(e, false)}
              >
                <span className="cr-path">
                  {e.favorite && '★ '}
                  {e.title}
                  <span style={{ color: 'var(--muted)', marginLeft: 10, fontSize: 12 }}>{e.note ? t('view.vault.note.chip') : [e.username, hostOf(e.url)].filter(Boolean).join(' · ')}</span>
                </span>
                {e.username && (
                  <button
                    className="btn btn-ghost btn-mini"
                    onClick={(ev) => {
                      ev.stopPropagation()
                      copy(e, true)
                    }}
                  >
                    {t('view.vault.copy-login')}
                  </button>
                )}
                {(e.has_password || e.note || e.ssh) && (
                  <button
                    className="btn btn-ghost btn-mini"
                    onClick={(ev) => {
                      ev.stopPropagation()
                      copy(e, false)
                    }}
                  >
                    {e.ssh ? t('view.vault.ssh.copy-public') : e.note ? t('view.vault.copy') : t('view.vault.copy-password')}
                  </button>
                )}
              </div>
            ))}
          </div>
          <div style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.quick.hints')}</div>
        </>
      )}
      <CopyNotice />
    </div>
  )
}

// ---------------------------------------------------------------- settings

/** In the main window: what the quick window is, its shortcut on or off, or how to bind it on Wayland. */
export function QuickSettingsModal({ onClose }: { onClose: () => void }) {
  const [status, setStatus] = useState<QuickStatus | null>(null)
  const [error, setError] = useState<string | null>(null)
  const key = navigator.userAgent.includes('Mac') ? t('view.vault.quick.key-mac') : t('view.vault.quick.key')

  useEffect(() => {
    invoke<QuickStatus>('quick_status').then(setStatus).catch((e) => setError(message(e)))
  }, [])

  async function toggle(enabled: boolean) {
    setError(null)
    try {
      setStatus(await invoke<QuickStatus>('quick_shortcut', { enabled }))
    } catch (e) {
      setError(message(e))
    }
  }

  return (
    <Modal onClose={onClose} style={{ maxWidth: 520 }}>
      <ModalHead title={t('view.vault.quick.title')} onClose={onClose} />
      <div style={{ display: 'flex', flexDirection: 'column', gap: 12, fontSize: 14 }}>
        <p>{t('view.vault.quick.intro')}</p>
        {status?.wayland ? (
          <>
            <p style={{ color: 'var(--muted)' }}>{t('view.vault.quick.wayland')}</p>
            <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <code className="mono form-preview" style={{ flex: 1, padding: '8px 12px', color: 'var(--ink)' }}>{COMMAND}</code>
              <button className="btn btn-ghost btn-mini" onClick={() => navigator.clipboard.writeText(COMMAND).catch(() => {})}>{t('view.vault.copy')}</button>
            </div>
            <p style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.quick.command-note')}</p>
          </>
        ) : (
          status && (
            <>
              <label className="form-check">
                <input type="checkbox" checked={status.enabled} onChange={(e) => toggle(e.target.checked)} />
                <span>{t('view.vault.quick.shortcut', { key })}</span>
              </label>
              {status.enabled && !status.active && <div className="form-warning">{t('view.vault.quick.taken')}</div>}
              <p style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.quick.running')}</p>
            </>
          )
        )}
        {error && <div className="form-warning">{error}</div>}
        <button className="btn btn-primary" style={{ alignSelf: 'flex-start' }} onClick={() => invoke('quick_open').catch((e) => setError(message(e)))}>
          {t('view.vault.quick.open')}
        </button>
      </div>
    </Modal>
  )
}
