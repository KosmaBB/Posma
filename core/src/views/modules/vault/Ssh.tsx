import { useState } from 'react'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { vaultCall, vaultPick, type PickedFile } from '../vaultApi'
import { message, ModalHead } from './common'

/** The start of a private key the vault keeps (ssh.rs is_private_key). */
export const isPrivateKey = (value: string): boolean => value.trimStart().startsWith('-----BEGIN OPENSSH PRIVATE KEY-----')

/** The vault's answer when a key file is passphrase-protected (ssh.rs PASSPHRASE_NEEDED). */
const PASSPHRASE_NEEDED = 'passphrase_needed'

type Mode = 'generate' | 'import'

interface Props {
  folderId: number
  onClose: () => void
  onCreated: (id: number) => void
}

/** A new SSH key: made in the vault (Ed25519) or read from an existing OpenSSH key file. */
export function SshKeyModal({ folderId, onClose, onCreated }: Props) {
  const [mode, setMode] = useState<Mode>('generate')
  const [title, setTitle] = useState('')
  const [comment, setComment] = useState('')
  const [path, setPath] = useState<PickedFile | null>(null)
  const [passphrase, setPassphrase] = useState('')
  const [askPassphrase, setAskPassphrase] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  async function pick() {
    try {
      const chosen = await vaultPick({ write: false, title: t('view.vault.ssh.pick') })
      if (!chosen) return
      setPath(chosen)
      setAskPassphrase(false)
      setPassphrase('')
      setError(null)
    } catch (e) {
      setError(message(e))
    }
  }

  async function submit() {
    setError(null)
    if (mode === 'import' && !path) return setError(t('view.vault.ssh.no-file'))
    setBusy(true)
    try {
      const id =
        mode === 'generate'
          ? await vaultCall<number>({ cmd: 'ssh_generate', folder_id: folderId, title, comment })
          : await vaultCall<number>({ cmd: 'ssh_import', folder_id: folderId, title, path: path?.token, passphrase: passphrase || null })
      onCreated(id)
    } catch (e) {
      const text = message(e)
      if (text === PASSPHRASE_NEEDED) setAskPassphrase(true)
      else setError(text)
    } finally {
      setBusy(false)
    }
  }

  const tab = (value: Mode) => (
    <button className={mode === value ? 'btn btn-primary btn-mini' : 'btn btn-ghost btn-mini'} aria-pressed={mode === value} onClick={() => setMode(value)}>
      {t(value === 'generate' ? 'view.vault.ssh.generate' : 'view.vault.ssh.import')}
    </button>
  )

  return (
    <Modal onClose={onClose} style={{ maxWidth: 520 }}>
      <ModalHead title={t('view.vault.ssh.title')} onClose={onClose} />
      <div style={{ display: 'flex', flexDirection: 'column', gap: 12, fontSize: 14 }}>
        <p style={{ color: 'var(--muted)' }}>{t('view.vault.ssh.intro')}</p>
        <div style={{ display: 'flex', gap: 6 }}>
          {tab('generate')}
          {tab('import')}
        </div>

        {mode === 'import' && (
          <div className="form-field">
            <span>{t('view.vault.ssh.file')}</span>
            <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <div className="mono form-preview" style={{ flex: 1, minWidth: 0, padding: '8px 12px', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', color: path ? 'var(--ink)' : 'var(--dim)' }} title={path?.path ?? ''}>
                {path?.path ?? t('view.vault.ssh.no-file')}
              </div>
              <button className="btn btn-ghost btn-mini" onClick={pick}>{t('view.vault.ssh.pick')}</button>
            </div>
          </div>
        )}
        {mode === 'import' && askPassphrase && (
          <label className="form-field">
            <span>{t('view.vault.ssh.passphrase')}</span>
            <input type="password" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} onKeyDown={(e) => e.key === 'Enter' && submit()} autoFocus />
          </label>
        )}
        {mode === 'import' && askPassphrase && <p style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.ssh.passphrase-note')}</p>}

        <label className="form-field">
          <span>{t('view.vault.entry.title')}</span>
          <input type="text" value={title} onChange={(e) => setTitle(e.target.value)} placeholder={mode === 'import' ? t('view.vault.ssh.title-from-key') : t('view.vault.ssh.title-hint')} />
        </label>
        {mode === 'generate' && (
          <label className="form-field">
            <span>{t('view.vault.ssh.comment')}</span>
            <input type="text" value={comment} onChange={(e) => setComment(e.target.value)} placeholder={t('view.vault.ssh.comment-hint')} />
          </label>
        )}

        {error && <div className="form-warning">{error}</div>}
        <div style={{ display: 'flex', gap: 10, marginTop: 4 }}>
          <button className="btn btn-ghost" onClick={onClose} disabled={busy}>{t('common.cancel')}</button>
          <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={submit} disabled={busy}>
            {busy ? t('view.vault.saving') : mode === 'generate' ? t('view.vault.ssh.create') : t('view.vault.ssh.read')}
          </button>
        </div>
      </div>
    </Modal>
  )
}

/** In an SSH entry's detail: the private key to a file (optionally passphrase-protected) and its public key next to it. */
export function SshSave({ id }: { id: number }) {
  const [passphrase, setPassphrase] = useState('')
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null)

  async function saveKey() {
    setResult(null)
    try {
      const file = await vaultPick({ write: true, title: t('view.vault.ssh.save'), fileName: 'id_ed25519' })
      if (!file) return
      await vaultCall<boolean>({ cmd: 'ssh_save', id, path: file.token, passphrase: passphrase || null })
      setPassphrase('')
      setResult({ ok: true, text: t('view.vault.ssh.saved', { path: file.path }) })
    } catch (e) {
      setResult({ ok: false, text: message(e) })
    }
  }

  return (
    <div className="form-field">
      <span>{t('view.vault.ssh.to-file')}</span>
      <div style={{ display: 'flex', gap: 6 }}>
        <input type="password" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} placeholder={t('view.vault.ssh.file-passphrase')} aria-label={t('view.vault.ssh.file-passphrase')} style={{ flex: 1 }} />
        <button className="btn btn-ghost btn-mini" onClick={saveKey}>{t('view.vault.ssh.save')}</button>
      </div>
      <div style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.ssh.save-note')}</div>
      {result && (result.ok ? <div style={{ fontSize: 12, color: 'var(--muted)' }}>{result.text}</div> : <div className="form-warning">{result.text}</div>)}
    </div>
  )
}
