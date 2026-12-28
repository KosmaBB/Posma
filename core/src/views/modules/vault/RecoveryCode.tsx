import { useState } from 'react'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { vaultCall } from '../vaultApi'
import { copySecret, message, ModalHead } from './common'

/**
 * Makes a recovery code and shows it once. Closing counts as done only
 * after the last group is typed back: proof it was written down, not just
 * seen.
 */
export function RecoveryCodeModal({ replacing, onClose, onDone }: { replacing: boolean; onClose: () => void; onDone: () => void }) {
  const [code, setCode] = useState<string | null>(null)
  const [check, setCheck] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  async function create() {
    setBusy(true)
    setError(null)
    try {
      setCode(await vaultCall<string>({ cmd: 'recovery_create' }))
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }

  const lastGroup = code?.split('-').pop() ?? ''
  const confirmed = check.trim().toUpperCase() === lastGroup

  return (
    <Modal onClose={code ? () => {} : onClose} style={{ maxWidth: 520 }}>
      {/* Once the code is shown the old one is gone: the only way out is through confirming it. */}
      {code ? <h3 style={{ marginBottom: 14 }}>{t('view.vault.recovery.title')}</h3> : <ModalHead title={t('view.vault.recovery.title')} onClose={onClose} />}
      {!code ? (
        <>
          <p style={{ fontSize: 14, lineHeight: 1.55, marginBottom: 10 }}>{t('view.vault.recovery.why')}</p>
          {replacing && <div className="form-warning" style={{ marginBottom: 10 }}>{t('view.vault.recovery.replacing')}</div>}
          {error && <div className="form-warning" style={{ marginBottom: 10 }}>{error}</div>}
          <div style={{ display: 'flex', gap: 10, marginTop: 6 }}>
            <button className="btn btn-ghost" onClick={onClose} disabled={busy}>{t('view.vault.later')}</button>
            <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={create} disabled={busy}>
              {busy ? t('view.vault.wait') : t('view.vault.recovery.create')}
            </button>
          </div>
        </>
      ) : (
        <>
          <p style={{ fontSize: 14, lineHeight: 1.55, marginBottom: 10 }}>{t('view.vault.recovery.write-down')}</p>
          <div className="form-preview mono" style={{ fontSize: 17, textAlign: 'center', letterSpacing: '0.06em', color: 'var(--ink)', padding: '16px 12px' }}>
            {code}
          </div>
          <button className="btn btn-ghost btn-mini" style={{ marginTop: 8, alignSelf: 'flex-start' }} onClick={() => copySecret(code)}>{t('view.vault.copy')}</button>
          <label className="form-field" style={{ marginTop: 14 }}>
            <span>{t('view.vault.recovery.check', { n: code.split('-').length })}</span>
            <input type="text" className="mono" autoComplete="off" spellCheck={false} maxLength={5} value={check} onChange={(e) => setCheck(e.target.value)} autoFocus />
          </label>
          <button className="btn btn-primary" style={{ width: '100%', justifyContent: 'center', marginTop: 12 }} onClick={onDone} disabled={!confirmed}>
            {t('view.vault.recovery.done')}
          </button>
        </>
      )}
    </Modal>
  )
}
