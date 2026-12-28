import { useCallback, useEffect, useState } from 'react'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { vaultCall } from '../vaultApi'
import { copySecret, message } from './common'

/** Without `onUse` it stands alone (from the vault's menu): copy is the way out. */
export function PasswordGenerator({ onUse, onClose }: { onUse?: (pw: string) => void; onClose: () => void }) {
  const [length, setLength] = useState(20)
  const [upper, setUpper] = useState(true)
  const [lower, setLower] = useState(true)
  const [digits, setDigits] = useState(true)
  const [symbols, setSymbols] = useState(true)
  const [generated, setGenerated] = useState('')
  const [error, setError] = useState<string | null>(null)

  const generate = useCallback(async () => {
    setError(null)
    try {
      setGenerated(await vaultCall<string>({ cmd: 'generate_password', length, upper, lower, digits, symbols }))
    } catch (e) {
      setError(message(e))
    }
  }, [length, upper, lower, digits, symbols])

  useEffect(() => {
    generate()
  }, [generate])

  return (
    <Modal onClose={onClose} style={{ maxWidth: 420 }}>
      <h3 style={{ marginBottom: 12 }}>{t('view.vault.generator.title')}</h3>
      <div className="form-preview mono" style={{ fontSize: 15, textAlign: 'center', marginBottom: 12, wordBreak: 'break-all', color: 'var(--ink)' }}>{generated}</div>
      {error && <div className="form-warning">{error}</div>}
      <label className="form-field">
        <span>{t('view.vault.generator.length', { n: length })}</span>
        <input type="range" min={8} max={64} value={length} onChange={(e) => setLength(Number(e.target.value))} />
      </label>
      <label className="form-check"><input type="checkbox" checked={upper} onChange={(e) => setUpper(e.target.checked)} /><span>{t('view.vault.generator.upper')}</span></label>
      <label className="form-check"><input type="checkbox" checked={lower} onChange={(e) => setLower(e.target.checked)} /><span>{t('view.vault.generator.lower')}</span></label>
      <label className="form-check"><input type="checkbox" checked={digits} onChange={(e) => setDigits(e.target.checked)} /><span>{t('view.vault.generator.digits')}</span></label>
      <label className="form-check"><input type="checkbox" checked={symbols} onChange={(e) => setSymbols(e.target.checked)} /><span>{t('view.vault.generator.symbols')}</span></label>

      <div style={{ display: 'flex', gap: 10, marginTop: 16 }}>
        <button className="btn btn-ghost" onClick={generate}>{t('view.vault.generator.regenerate')}</button>
        <button className="btn btn-ghost" onClick={() => copySecret(generated)}>{t('view.vault.copy')}</button>
        {onUse ? (
          <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={() => { onUse(generated); onClose() }}>{t('view.vault.generator.use')}</button>
        ) : (
          <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={onClose}>{t('view.vault.close')}</button>
        )}
      </div>
    </Modal>
  )
}
