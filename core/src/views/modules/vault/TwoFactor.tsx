import { useEffect, useState } from 'react'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { vaultCall } from '../vaultApi'
import { CodeInput, message, ModalHead, PinInput, pinOk } from './common'
import type { TwoFactorSetup, VaultStatus } from './types'

/** The empty border QR readers need around the code, in cells. */
const QUIET_ZONE = 4

/** The QR code as one SVG path, dark on white whatever the theme: phones read it that way. */
function QrCode({ setup }: { setup: TwoFactorSetup }) {
  const side = setup.size + 2 * QUIET_ZONE
  let path = ''
  for (let i = 0; i < setup.cells.length; i++) {
    if (setup.cells[i] === '1') path += `M${(i % setup.size) + QUIET_ZONE} ${Math.floor(i / setup.size) + QUIET_ZONE}h1v1h-1z`
  }
  return (
    <svg viewBox={`0 0 ${side} ${side}`} width={220} height={220} role="img" aria-label={t('view.vault.two-factor.qr')} shapeRendering="crispEdges" style={{ alignSelf: 'center', borderRadius: 'var(--radius-sm)' }}>
      <rect width={side} height={side} fill="#fff" />
      <path d={path} fill="#000" />
    </svg>
  )
}

/**
 * 2FA for unlocking (modules/vault/src/two_factor.rs). Turning it on shows
 * the secret once and takes a code from the app as proof it was scanned;
 * turning it off takes the PIN.
 */
export function TwoFactorModal({ onClose }: { onClose: () => void }) {
  const [on, setOn] = useState<boolean | null>(null)
  const [setup, setSetup] = useState<TwoFactorSetup | null>(null)
  const [code, setCode] = useState('')
  const [pin, setPin] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [done, setDone] = useState<string | null>(null)

  useEffect(() => {
    vaultCall<VaultStatus>({ cmd: 'status' })
      .then((s) => setOn(s.two_factor))
      .catch((e) => setError(message(e)))
  }, [])

  async function run(action: () => Promise<void>) {
    setBusy(true)
    setError(null)
    try {
      await action()
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }

  const begin = () => run(async () => setSetup(await vaultCall<TwoFactorSetup>({ cmd: 'two_factor_begin' })))
  const enable = () =>
    run(async () => {
      if (code.length !== 6) return
      if (await vaultCall<boolean>({ cmd: 'two_factor_enable', code })) setDone(t('view.vault.two-factor.enabled'))
      else {
        setCode('')
        setError(t('view.vault.two-factor.enable-wrong'))
      }
    })
  const disable = () =>
    run(async () => {
      if (!pinOk(pin)) return setError(t('view.vault.pin-length'))
      await vaultCall<boolean>({ cmd: 'two_factor_disable', pin })
      setDone(t('view.vault.two-factor.disabled'))
    })

  const text = { fontSize: 14, lineHeight: 1.55 } as const
  const quiet = { ...text, color: 'var(--muted)', fontSize: 13 } as const
  const wide = { width: '100%', justifyContent: 'center' } as const
  let body
  if (done) body = <div className="glass empty-state" style={{ padding: 20 }}>{done}</div>
  else if (on === null) body = error ? null : <p style={text}>{t('view.vault.wait')}</p>
  else if (on)
    body = (
      <>
        <p style={text}>{t('view.vault.two-factor.on')}</p>
        <p style={quiet}>{t('view.vault.two-factor.when')}</p>
        <PinInput label={t('view.vault.pin')} value={pin} onChange={setPin} onEnter={disable} autoFocus />
        <button className="btn btn-primary btn-danger" style={wide} onClick={disable} disabled={busy || !pinOk(pin)}>
          {busy ? t('view.vault.wait') : t('view.vault.two-factor.disable')}
        </button>
      </>
    )
  else if (!setup)
    body = (
      <>
        <p style={text}>{t('view.vault.two-factor.why')}</p>
        <p style={quiet}>{t('view.vault.two-factor.when')}</p>
        <div className="form-warning">{t('view.vault.two-factor.phone-only')}</div>
        <button className="btn btn-primary" style={wide} onClick={begin} disabled={busy}>
          {busy ? t('view.vault.wait') : t('view.vault.two-factor.start')}
        </button>
      </>
    )
  else
    body = (
      <>
        <p style={text}>{t('view.vault.two-factor.scan')}</p>
        <QrCode setup={setup} />
        <div className="form-preview mono" style={{ fontSize: 14, textAlign: 'center', letterSpacing: '0.06em', color: 'var(--ink)', padding: '10px 12px', overflowWrap: 'anywhere' }}>
          {setup.secret}
        </div>
        <p style={quiet}>{t('view.vault.two-factor.lost-phone')}</p>
        <CodeInput value={code} onChange={setCode} onEnter={enable} autoFocus />
        <button className="btn btn-primary" style={wide} onClick={enable} disabled={busy || code.length !== 6}>
          {busy ? t('view.vault.wait') : t('view.vault.two-factor.enable')}
        </button>
      </>
    )

  return (
    <Modal onClose={onClose} style={{ maxWidth: 440 }}>
      <ModalHead title={t('view.vault.two-factor.title')} onClose={onClose} />
      <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
        {body}
        {error && <div className="form-warning">{error}</div>}
      </div>
    </Modal>
  )
}
