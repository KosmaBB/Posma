import { useEffect, useState } from 'react'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { type PickedFile, vaultCall, vaultPick } from '../vaultApi'
import { formatDate, message, ModalHead, PinInput, pinOk } from './common'
import type { FolderOption } from './EntryForm'
import { type ImportPlan, type ImportPreview, ImportStep } from './ImportStep'
import type { RecoveryStatus } from './types'

interface Props {
  folders: FolderOption[]
  rootId: number
  onClose: () => void
  /** Opens the recovery code window; `replacing` when one exists already. */
  onRecovery: (replacing: boolean) => void
  /** An import went to this folder: show it. */
  onImported: (folderId: number) => void
}

const today = () => new Date().toISOString().slice(0, 10)

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 18 }}>
      <div className="section-head" style={{ marginTop: 4 }}><h2 style={{ fontSize: 14 }}>{title}</h2></div>
      {children}
    </section>
  )
}

/** Backups, the recovery code, imports and plain exports — everything that moves the vault. */
export function DataModal({ folders, rootId, onClose, onRecovery, onImported }: Props) {
  const [recovery, setRecovery] = useState<RecoveryStatus | null>(null)
  const [format, setFormat] = useState<'csv' | 'json'>('csv')
  const [pin, setPin] = useState('')
  const [incoming, setIncoming] = useState<{ file: PickedFile; preview: ImportPreview } | null>(null)
  const [busy, setBusy] = useState(false)
  const [done, setDone] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    vaultCall<RecoveryStatus>({ cmd: 'recovery_status' }).then(setRecovery).catch((e) => setError(message(e)))
  }, [])

  async function run(action: () => Promise<string | null>) {
    setBusy(true)
    setError(null)
    setDone(null)
    try {
      setDone(await action())
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }

  const backup = () =>
    run(async () => {
      const file = await vaultPick({ write: true, title: t('view.vault.data.backup-save'), fileName: `posma-sejf-${today()}.posmavault`, filters: [{ name: 'POSMA', extensions: ['posmavault'] }] })
      if (!file) return null
      const info = await vaultCall<{ entries: number; skipped: number }>({ cmd: 'backup_write', path: file.token })
      const done = t('view.vault.data.backup-done', { n: info.entries })
      return info.skipped ? `${done} ${t('view.vault.data.backup-skipped', { n: info.skipped })}` : done
    })

  const importFile = () =>
    run(async () => {
      const file = await vaultPick({ write: false, title: t('view.vault.data.import-pick'), filters: [{ name: 'CSV / JSON', extensions: ['csv', 'json'] }] })
      if (!file) return null
      setIncoming({ file, preview: await vaultCall<ImportPreview>({ cmd: 'import_preview', path: file.token }) })
      return null
    })

  const importNow = (plan: ImportPlan) =>
    run(async () => {
      if (!incoming) return null
      const report = await vaultCall<{ imported: number; folder_id: number; folder: string }>({ cmd: 'import_file', path: incoming.file.token, ...plan })
      setIncoming(null)
      onImported(report.folder_id)
      const moved = plan.moves.length
      if (moved === report.imported) return t('view.vault.data.import-done-all-moved', { n: report.imported })
      return t(moved ? 'view.vault.data.import-done-moved' : 'view.vault.data.import-done', { n: report.imported, moved, folder: report.folder })
    })

  const exportPlain = () =>
    run(async () => {
      if (!pinOk(pin)) throw new Error(t('view.vault.pin-length'))
      const file = await vaultPick({ write: true, title: t('view.vault.data.export-save'), fileName: `posma-hasla-${today()}.${format}`, filters: [{ name: format.toUpperCase(), extensions: [format] }] })
      if (!file) return null
      const n = await vaultCall<number>({ cmd: 'export_plain', pin, path: file.token, format })
      setPin('')
      return t('view.vault.data.export-done', { n })
    })

  if (incoming)
    return (
      <Modal onClose={onClose} style={{ maxWidth: 640, maxHeight: '90vh', overflowY: 'auto' }}>
        <ModalHead title={t('view.vault.data.import')} onClose={onClose} />
        {error && <div className="form-warning" style={{ marginBottom: 12 }}>{error}</div>}
        <ImportStep
          preview={incoming.preview}
          folders={folders}
          rootId={rootId}
          busy={busy}
          onImport={importNow}
          onCancel={() => {
            setIncoming(null)
            setError(null)
          }}
        />
      </Modal>
    )

  return (
    <Modal onClose={onClose} style={{ maxWidth: 580, maxHeight: '90vh', overflowY: 'auto' }}>
      <ModalHead title={t('view.vault.data.title')} onClose={onClose} />
      {done && <div className="form-preview" style={{ marginBottom: 12, color: 'var(--ink)' }}>{done}</div>}
      {error && <div className="form-warning" style={{ marginBottom: 12 }}>{error}</div>}

      <Section title={t('view.vault.recovery.title')}>
        <p style={{ fontSize: 13, color: 'var(--muted)' }}>
          {recovery?.set ? t('view.vault.data.recovery-set', { date: formatDate(recovery.created) }) : t('view.vault.data.recovery-missing')}
        </p>
        <button className={`btn btn-mini ${recovery?.set ? 'btn-ghost' : 'btn-primary'}`} style={{ alignSelf: 'flex-start' }} onClick={() => onRecovery(!!recovery?.set)} disabled={!recovery}>
          {recovery?.set ? t('view.vault.recovery.replace') : t('view.vault.recovery.create')}
        </button>
      </Section>

      <Section title={t('view.vault.data.backup')}>
        <p style={{ fontSize: 13, color: 'var(--muted)' }}>{t('view.vault.data.backup-note')}</p>
        <button className="btn btn-ghost btn-mini" style={{ alignSelf: 'flex-start' }} onClick={backup} disabled={busy || !recovery?.set}>{t('view.vault.data.backup-button')}</button>
      </Section>

      <Section title={t('view.vault.data.import')}>
        <p style={{ fontSize: 13, color: 'var(--muted)' }}>{t('view.vault.data.import-note')}</p>
        <button className="btn btn-ghost btn-mini" style={{ alignSelf: 'flex-start' }} onClick={importFile} disabled={busy}>{t('view.vault.data.import-button')}</button>
      </Section>

      <Section title={t('view.vault.data.export')}>
        <div className="form-warning">{t('view.vault.data.export-warning')}</div>
        <div className="diskmap-viewtabs" style={{ alignSelf: 'flex-start' }} role="radiogroup">
          {(['csv', 'json'] as const).map((f) => (
            <button key={f} role="radio" aria-checked={format === f} className={`diskmap-viewtab ${format === f ? 'active' : ''}`} onClick={() => setFormat(f)}>
              {f === 'csv' ? t('view.vault.data.export-csv') : t('view.vault.data.export-json')}
            </button>
          ))}
        </div>
        <PinInput label={t('view.vault.pin')} value={pin} onChange={setPin} onEnter={exportPlain} />
        <button className="btn btn-ghost btn-mini" style={{ alignSelf: 'flex-start' }} onClick={exportPlain} disabled={busy || !pinOk(pin)}>{t('view.vault.data.export-button')}</button>
      </Section>
    </Modal>
  )
}
