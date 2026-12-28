import { useState } from 'react'
import { Modal } from '../../../components/Modal'
import { confirmAction } from '../../../components/confirm'
import { t } from '../../../i18n'
import { vaultCall } from '../vaultApi'
import { message, ModalHead } from './common'
import type { TemplateField, TemplateInfo } from './types'

type Draft = { id: number | null; name: string; fields: TemplateField[] }

/** Lists the templates and edits one at a time. Entries keep their fields whatever happens here. */
export function TemplatesModal({ templates, onClose, onChanged }: { templates: TemplateInfo[]; onClose: () => void; onChanged: () => void }) {
  const [draft, setDraft] = useState<Draft | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  function setField(index: number, change: Partial<TemplateField>) {
    setDraft((d) => d && { ...d, fields: d.fields.map((f, i) => (i === index ? { ...f, ...change } : f)) })
  }

  async function run(action: () => Promise<unknown>) {
    setBusy(true)
    setError(null)
    try {
      await action()
      onChanged()
      setDraft(null)
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }

  const save = () =>
    run(async () => {
      if (!draft) return
      const fields = draft.fields.filter((f) => f.name.trim())
      if (draft.id === null) await vaultCall<number>({ cmd: 'add_template', name: draft.name, fields })
      else await vaultCall<boolean>({ cmd: 'update_template', id: draft.id, name: draft.name, fields })
    })

  async function remove() {
    if (draft?.id == null || !(await confirmAction(t('view.vault.templates.confirm-delete', { name: draft.name })))) return
    const id = draft.id
    run(() => vaultCall<boolean>({ cmd: 'delete_template', id }))
  }

  return (
    <Modal onClose={onClose} style={{ maxWidth: 520, maxHeight: '90vh', overflowY: 'auto' }}>
      <ModalHead title={t('view.vault.templates.title')} onClose={onClose} />
      {error && <div className="form-warning" style={{ marginBottom: 10 }}>{error}</div>}
      {!draft ? (
        <>
          <p style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 10 }}>{t('view.vault.templates.note')}</p>
          <div className="clean-list">
            {templates.map((tm) => (
              <button
                key={tm.id}
                className="glass clean-row"
                style={{ cursor: 'pointer', opacity: 1, width: '100%', textAlign: 'left', font: 'inherit', color: 'inherit' }}
                onClick={() => setDraft({ id: tm.id, name: tm.name, fields: tm.fields })}
              >
                <span className="cr-path">
                  {tm.name}
                  <span style={{ display: 'block', marginTop: 2, fontSize: 12, color: 'var(--dim)', overflow: 'hidden', textOverflow: 'ellipsis' }}>{tm.fields.map((f) => f.name).join(' · ') || '—'}</span>
                </span>
              </button>
            ))}
          </div>
          <button className="btn btn-primary btn-mini" style={{ marginTop: 12 }} onClick={() => setDraft({ id: null, name: '', fields: [{ name: '', secret: false }] })}>
            {t('view.vault.templates.new')}
          </button>
        </>
      ) : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <label className="form-field">
            <span>{t('view.vault.templates.name')}</span>
            <input type="text" value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} autoFocus />
          </label>
          <span style={{ fontSize: 13, color: 'var(--muted)' }}>{t('view.vault.templates.fields')}</span>
          {draft.fields.map((f, i) => (
            <div key={i} className="form-field" style={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
              <input type="text" value={f.name} onChange={(e) => setField(i, { name: e.target.value })} placeholder={t('view.vault.entry.field-name')} />
              <label className="form-check" title={t('view.vault.entry.secret-hint')}>
                <input type="checkbox" checked={f.secret} onChange={(e) => setField(i, { secret: e.target.checked })} />
                <span>{t('view.vault.entry.secret')}</span>
              </label>
              <button
                className="btn btn-ghost btn-mini"
                aria-label={t('view.vault.entry.remove-field')}
                onClick={() => setDraft({ ...draft, fields: draft.fields.filter((_, j) => j !== i) })}
              >
                ×
              </button>
            </div>
          ))}
          <button className="btn btn-ghost btn-mini" style={{ alignSelf: 'flex-start' }} onClick={() => setDraft({ ...draft, fields: [...draft.fields, { name: '', secret: false }] })}>
            {t('view.vault.entry.add-field')}
          </button>
          <div style={{ display: 'flex', gap: 10, marginTop: 8 }}>
            <button className="btn btn-ghost" onClick={() => setDraft(null)} disabled={busy}>{t('view.vault.back')}</button>
            {draft.id !== null && <button className="btn btn-ghost" style={{ color: 'var(--critical)' }} onClick={remove} disabled={busy}>{t('common.remove')}</button>}
            <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={save} disabled={busy || !draft.name.trim()}>
              {busy ? t('view.vault.saving') : t('view.vault.save')}
            </button>
          </div>
        </div>
      )}
    </Modal>
  )
}
