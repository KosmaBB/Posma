import { useState } from 'react'
import { Icon } from '../../../components/Icons'
import { confirmAction } from '../../../components/confirm'
import { t } from '../../../i18n'
import { vaultCall, vaultPick, type PickedFile } from '../vaultApi'
import { CodeInput, message, PinInput, pinOk, unlockError } from './common'
import type { UnlockResult } from './types'

type Screen = 'pin' | 'recover' | 'restore'

interface Props {
  mode: 'create' | 'unlock'
  /** Whether this vault has a recovery code to fall back on. */
  hasRecovery: boolean
  /** The theft guard locked it; after unlocking, the alarm says what left. */
  alarm?: boolean
  /** The unlock needs the 2FA code too. */
  codeNeeded?: boolean
  /** `created` is true for a brand-new vault, which still needs its recovery code. */
  onReady: (created: boolean) => void
  onReset: () => void
}

// Wraps: "I forgot my PIN…" runs past a 420 px card in capitals.
const fullWidth = { width: '100%', justifyContent: 'center', textAlign: 'center', whiteSpace: 'normal', marginTop: 12 } as const

export function UnlockOrCreate({ mode, hasRecovery, alarm, codeNeeded, onReady, onReset }: Props) {
  const [screen, setScreen] = useState<Screen>('pin')
  const [pin, setPin] = useState('')
  // Also shown after a "wrong code" answer: the screen may have locked while this one was up.
  const [askCode, setAskCode] = useState(!!codeNeeded)
  const [otp, setOtp] = useState('')
  const [confirm, setConfirm] = useState('')
  const [code, setCode] = useState('')
  const [backupPath, setBackupPath] = useState<PickedFile | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [keyMissing, setKeyMissing] = useState(false)
  /** Creating or restoring found another vault's key in the keychain. */
  const [keyTaken, setKeyTaken] = useState(false)

  function go(next: Screen) {
    setScreen(next)
    setError(null)
    setPin('')
    setConfirm('')
  }

  async function run(action: () => Promise<void>) {
    setBusy(true)
    setError(null)
    try {
      await action()
    } catch (e) {
      const text = message(e)
      setKeyTaken(text === 'key_exists')
      setError(text === 'key_exists' ? t('view.vault.create.key-exists') : text)
    } finally {
      setBusy(false)
    }
  }

  /** The new PIN and its repeat, checked before anything is sent. */
  function newPinOk(): boolean {
    if (!pinOk(pin)) setError(t('view.vault.pin-length'))
    else if (pin !== confirm) setError(t('view.vault.unlock.pin-mismatch'))
    else return true
    return false
  }

  const submitPin = () =>
    run(async () => {
      if (mode === 'create') {
        if (!newPinOk()) return
        await vaultCall<boolean>({ cmd: 'create', pin })
        onReady(true)
        return
      }
      if (!pinOk(pin)) return setError(t('view.vault.pin-length'))
      const result = await vaultCall<UnlockResult>({ cmd: 'unlock', pin, code: askCode ? otp : undefined })
      if (result.status === 'success') return onReady(false)
      if (result.status === 'key_missing') {
        setKeyMissing(true)
        if (hasRecovery) go('recover')
        return
      }
      if (result.status === 'wrong_code' || result.status === 'code_needed') {
        setAskCode(true)
        setOtp('')
      }
      setError(unlockError(result))
    })

  const recover = () =>
    run(async () => {
      if (!newPinOk()) return
      await vaultCall<boolean>({ cmd: 'recovery_unlock', code, pin })
      onReady(false)
    })

  const pickBackup = () =>
    run(async () => {
      const picked = await vaultPick({ write: false, title: t('view.vault.restore.pick'), filters: [{ name: 'POSMA', extensions: ['posmavault'] }] })
      if (picked) setBackupPath(picked)
    })

  const restore = () =>
    run(async () => {
      if (!backupPath) return setError(t('view.vault.restore.no-file'))
      if (!newPinOk()) return
      await vaultCall<number>({ cmd: 'backup_restore', path: backupPath.token, code, pin })
      onReady(false)
    })

  const startOver = () =>
    run(async () => {
      if (!(await confirmAction(t('view.vault.unlock.confirm-reset')))) return
      // The sidecar refuses unless the key really is gone, whatever this screen believes.
      await vaultCall<boolean>({ cmd: 'reset' })
      onReset()
    })

  const dropOldKey = () =>
    run(async () => {
      if (!(await confirmAction(t('view.vault.create.confirm-drop-key')))) return
      // This vault is empty, so wiping it removes only the old key.
      await vaultCall<boolean>({ cmd: 'drop_key' })
      setKeyTaken(false)
    })
  const dropKeyButton = keyTaken && (
    <button className="btn btn-ghost btn-mini" style={{ ...fullWidth, color: 'var(--critical)' }} onClick={dropOldKey} disabled={busy}>
      {t('view.vault.create.drop-key')}
    </button>
  )

  const forgotPin = () => {
    if (hasRecovery) return go('recover')
    // A vault is destroyed only with its PIN (menu: Destroy vault); without PIN and code the app may do nothing.
    run(async () => {
      throw new Error(t('view.vault.nuke.forgot-help'))
    })
  }

  const title =
    screen === 'recover' ? t('view.vault.recover.title') : screen === 'restore' ? t('view.vault.restore.title') : mode === 'create' ? t('view.vault.create.title') : t('view.vault.unlock.title')
  const note =
    screen === 'recover'
      ? keyMissing
        ? t('view.vault.recover.note-key')
        : t('view.vault.recover.note')
      : screen === 'restore'
        ? t('view.vault.restore.note')
        : mode === 'create'
          ? t('view.vault.create.note')
          : t('view.vault.unlock.note')

  const codeInput = (
    <label className="form-field">
      <span>{t('view.vault.recovery.code')}</span>
      <input
        type="text"
        className="mono"
        autoComplete="off"
        spellCheck={false}
        value={code}
        onChange={(e) => setCode(e.target.value.toUpperCase())}
        placeholder="XXXXX-XXXXX-XXXXX-XXXXX-XXXXX-XXXXX"
        autoFocus
      />
    </label>
  )
  const newPins = (onEnter: () => void, focus = false) => (
    <>
      <PinInput label={screen === 'pin' ? t('view.vault.pin') : t('view.vault.change-pin.new')} value={pin} onChange={setPin} onEnter={onEnter} autoFocus={focus} />
      <PinInput label={t('view.vault.create.repeat-pin')} value={confirm} onChange={setConfirm} onEnter={onEnter} />
    </>
  )

  return (
    <div className="glass empty-state" style={{ textAlign: 'left', maxWidth: 420, margin: '40px auto', padding: 36, display: 'flex', flexDirection: 'column', gap: 12 }}>
      <div className="ico-badge" style={{ margin: '0 auto 2px', width: 46, height: 46 }}>
        <Icon name="vault" />
      </div>
      <h2 style={{ textAlign: 'center' }}>{title}</h2>
      <p style={{ textAlign: 'center', color: 'var(--muted)', fontSize: 13, marginBottom: 6 }}>{note}</p>
      {mode === 'unlock' && alarm && <div className="form-warning">{t('view.vault.alarm.banner')}</div>}

      {screen === 'pin' && (
        <>
          {mode === 'create' ? newPins(submitPin, true) : <PinInput label={t('view.vault.pin')} value={pin} onChange={setPin} onEnter={() => !busy && submitPin()} autoFocus />}
          {mode === 'unlock' && askCode && <CodeInput value={otp} onChange={setOtp} onEnter={() => !busy && submitPin()} />}
          {keyMissing && <div className="form-warning">{t('view.vault.unlock.key-missing')}</div>}
          {error && <div className="form-warning">{error}</div>}
          {dropKeyButton}
          {keyMissing ? (
            <button className="btn btn-primary btn-danger" style={fullWidth} onClick={startOver} disabled={busy}>
              {busy ? t('view.vault.wait') : t('view.vault.unlock.start-over')}
            </button>
          ) : (
            <button className="btn btn-primary" style={fullWidth} onClick={submitPin} disabled={busy || !pinOk(pin) || (mode === 'unlock' && askCode && otp.length !== 6)}>
              {busy ? t('view.vault.wait') : mode === 'create' ? t('view.vault.create.submit') : t('view.vault.unlock.submit')}
            </button>
          )}
          {mode === 'unlock' && !keyMissing && (
            <button className="btn btn-ghost btn-mini" style={fullWidth} onClick={forgotPin} disabled={busy}>
              {hasRecovery ? t('view.vault.recover.forgot') : t('view.vault.nuke.forgot')}
            </button>
          )}
          {mode === 'create' && (
            <button className="btn btn-ghost btn-mini" style={fullWidth} onClick={() => go('restore')} disabled={busy}>
              {t('view.vault.restore.link')}
            </button>
          )}
        </>
      )}

      {screen === 'recover' && (
        <>
          {codeInput}
          {newPins(recover)}
          {error && <div className="form-warning">{error}</div>}
          <button className="btn btn-primary" style={fullWidth} onClick={recover} disabled={busy || !code.trim()}>
            {busy ? t('view.vault.recover.working') : t('view.vault.recover.submit')}
          </button>
          <button className="btn btn-ghost btn-mini" style={fullWidth} onClick={() => go('pin')} disabled={busy}>
            {t('view.vault.back')}
          </button>
        </>
      )}

      {screen === 'restore' && (
        <>
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <button className="btn btn-ghost btn-mini" onClick={pickBackup} disabled={busy}>{t('view.vault.restore.pick')}</button>
            <span className="mono" style={{ fontSize: 12, color: 'var(--muted)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {backupPath?.path ?? t('view.vault.restore.no-file')}
            </span>
          </div>
          {codeInput}
          {newPins(restore)}
          {error && <div className="form-warning">{error}</div>}
          {dropKeyButton}
          <button className="btn btn-primary" style={fullWidth} onClick={restore} disabled={busy || !backupPath || !code.trim()}>
            {busy ? t('view.vault.recover.working') : t('view.vault.restore.submit')}
          </button>
          <button className="btn btn-ghost btn-mini" style={fullWidth} onClick={() => go('pin')} disabled={busy}>
            {t('view.vault.back')}
          </button>
        </>
      )}
    </div>
  )
}
