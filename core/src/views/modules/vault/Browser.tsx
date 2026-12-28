import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { message, ModalHead } from './common'

/** browser.rs BrowserStatus. */
interface BrowserStatus {
  enabled: boolean
  listening: boolean
  problem: string | null
  browsers: { name: string; connected: boolean }[]
  extension_dir: string | null
}

/** Turning the browser extension's link to the vault on or off, and how to install the extension. */
export function BrowserSettingsModal({ onClose }: { onClose: () => void }) {
  const [status, setStatus] = useState<BrowserStatus | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    invoke<BrowserStatus>('browser_status').then(setStatus).catch((e) => setError(message(e)))
  }, [])

  async function toggle(enabled: boolean) {
    setError(null)
    setBusy(true)
    try {
      setStatus(await invoke<BrowserStatus>('browser_set', { enabled }))
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }

  const dir = status?.extension_dir
  return (
    <Modal onClose={onClose} style={{ maxWidth: 560 }}>
      <ModalHead title={t('view.vault.browser.title')} onClose={onClose} />
      <div style={{ display: 'flex', flexDirection: 'column', gap: 12, fontSize: 14 }}>
        <p>{t('view.vault.browser.intro')}</p>
        {status && (
          <label className="form-check">
            <input type="checkbox" checked={status.enabled} disabled={busy} onChange={(e) => toggle(e.target.checked)} />
            <span>{t('view.vault.browser.enable')}</span>
          </label>
        )}
        {status?.enabled && (
          <div className="form-field">
            <span>{t('view.vault.browser.browsers')}</span>
            {status.browsers.length === 0 && <p style={{ color: 'var(--muted)' }}>{t('view.vault.browser.none')}</p>}
            {status.browsers.map((b) => (
              <div key={b.name} style={{ display: 'flex', justifyContent: 'space-between', fontSize: 13 }}>
                <span>{b.name}</span>
                <span style={{ color: b.connected ? 'var(--muted)' : 'var(--warn)' }}>{t(b.connected ? 'view.vault.browser.connected' : 'view.vault.browser.not-connected')}</span>
              </div>
            ))}
            {status.problem && <div className="form-warning">{t('view.vault.browser.problem', { why: status.problem })}</div>}
          </div>
        )}
        {status?.enabled && (
          <div className="form-field">
            <span>{t('view.vault.browser.install')}</span>
            <p style={{ color: 'var(--muted)' }}>{t('view.vault.browser.install-chromium')}</p>
            {dir && (
              <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                <code className="mono form-preview" style={{ flex: 1, minWidth: 0, padding: '8px 12px', color: 'var(--ink)', overflowWrap: 'anywhere' }}>{dir}</code>
                <button className="btn btn-ghost btn-mini" onClick={() => navigator.clipboard.writeText(dir).catch(() => {})}>{t('view.vault.copy')}</button>
              </div>
            )}
            <p style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.browser.install-firefox')}</p>
            <p style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.browser.sandboxed')}</p>
          </div>
        )}
        {error && <div className="form-warning">{error}</div>}
      </div>
    </Modal>
  )
}
