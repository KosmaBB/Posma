import { useState } from 'react'
import { Modal } from '../../../components/Modal'
import { t } from '../../../i18n'
import { vaultCall } from '../vaultApi'
import { copySecret, isPasswordLike, message, STRENGTH_LABEL } from './common'
import { PasswordGenerator } from './Generator'
import type { EntryDetail, Field, TemplateInfo } from './types'

export interface FolderOption {
  id: number
  label: string
}

interface Props {
  templates: TemplateInfo[]
  folders: FolderOption[]
  folderId: number
  existing: EntryDetail | null
  /** A new secure note: the template without fields, room for text. */
  note?: boolean
  /** A new entry from this template, by name (the vault's own: 'Karta kredytowa', 'Tożsamość'). */
  template?: string
  onSaved: () => void
  onClose: () => void
}

/** A field as the form holds it: a template's field shows its name as a label, the user's own field (`custom`) as an input. */
type FormField = Field & { custom: boolean }

/** The template's fields with whatever values the entry already had under those names, then the rest. */
function fieldsFor(template: TemplateInfo | undefined, current: FormField[]): FormField[] {
  const fromTemplate = (template?.fields ?? []).map((f) => ({ name: f.name, secret: f.secret, value: current.find((c) => c.name === f.name)?.value ?? '', custom: false }))
  const rest = current.filter((c) => c.value && !fromTemplate.some((f) => f.name === c.name)).map((c) => ({ ...c, custom: true }))
  return [...fromTemplate, ...rest]
}

/** An existing entry's fields in its own order; those its template does not name are the user's own. */
function marked(fields: Field[], template: TemplateInfo | undefined): FormField[] {
  return fields.map((f) => ({ ...f, custom: !template?.fields.some((tf) => tf.name === f.name) }))
}

/** A 2FA secret or backup codes: kept next to the password, the second factor stops being second. */
function holdsSecondFactor(fields: Field[]): boolean {
  return fields.some((f) => /^otpauth:\/\//i.test(f.value.trim()) || /\b(2fa|totp|otp|mfa)\b|kody zapasowe|kody odzyskiwania|backup codes|recovery codes/i.test(f.name))
}

const input = { padding: '9px 12px', background: 'var(--bg)', border: 'var(--hair) solid var(--border-strong)', borderRadius: 'var(--radius-sm)', color: 'var(--ink)', fontSize: 14 }

export function EntryForm({ templates, folders, folderId, existing, note, template, onSaved, onClose }: Props) {
  const firstTemplate = existing
    ? null
    : ((note ? templates.find((tm) => tm.fields.length === 0) : templates.find((tm) => tm.name === (template ?? 'Login'))) ?? templates.find((tm) => tm.name === 'Login') ?? templates[0] ?? null)
  const [title, setTitle] = useState(existing?.title ?? '')
  const [templateId, setTemplateId] = useState<number | null>(existing ? existing.template_id : (firstTemplate?.id ?? null))
  const [folder, setFolder] = useState(existing?.folder_id ?? folderId)
  const [fields, setFields] = useState<FormField[]>(() =>
    existing ? marked(existing.fields, templates.find((tm) => tm.id === existing.template_id)) : fieldsFor(firstTemplate ?? undefined, []),
  )
  const [notes, setNotes] = useState(existing?.notes ?? '')
  const [tags, setTags] = useState((existing?.tags ?? []).join(', '))
  const [reveal, setReveal] = useState<Set<number>>(new Set())
  const [strengths, setStrengths] = useState<Record<number, number>>({})
  const [generatorFor, setGeneratorFor] = useState<number | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  function update(index: number, change: Partial<FormField>) {
    setFields((prev) => prev.map((f, i) => (i === index ? { ...f, ...change } : f)))
    const next = { ...fields[index], ...change }
    if (change.value !== undefined && isPasswordLike(next) && next.value) {
      vaultCall<number>({ cmd: 'estimate_strength', password: next.value })
        .then((s) => setStrengths((prev) => ({ ...prev, [index]: s })))
        .catch(() => {})
    }
  }

  function toggleReveal(index: number) {
    setReveal((prev) => {
      const next = new Set(prev)
      if (next.has(index)) next.delete(index)
      else next.add(index)
      return next
    })
  }

  function chooseTemplate(id: number | null) {
    setTemplateId(id)
    setFields((prev) => fieldsFor(templates.find((tm) => tm.id === id), prev))
    setStrengths({})
    setReveal(new Set())
  }

  function removeField(index: number) {
    setFields((prev) => prev.filter((_, i) => i !== index))
    setStrengths({})
    setReveal(new Set())
  }

  async function save() {
    if (!title.trim()) return setError(t('view.vault.entry.title-required'))
    setBusy(true)
    setError(null)
    const payload = {
      title,
      template_id: templateId,
      fields: fields.map(({ name, value, secret }) => ({ name, value, secret })),
      notes,
      tags: tags.split(',').map((tag) => tag.trim()).filter(Boolean),
    }
    try {
      if (existing) {
        await vaultCall<boolean>({ cmd: 'update_entry', id: existing.id, ...payload })
        if (folder !== existing.folder_id) await vaultCall<boolean>({ cmd: 'move_entry', id: existing.id, new_folder_id: folder })
      } else {
        await vaultCall<number>({ cmd: 'add_entry', folder_id: folder, ...payload })
      }
      onSaved()
      onClose()
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <>
      <Modal onClose={onClose} style={{ maxWidth: 600, maxHeight: '90vh', overflowY: 'auto' }}>
        <h3 style={{ marginBottom: 12 }}>{existing ? t('view.vault.entry.edit') : note ? t('view.vault.note.new') : t('view.vault.entry.new')}</h3>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
          <label className="form-field">
            <span>{t('view.vault.entry.title')}</span>
            <input type="text" value={title} onChange={(e) => setTitle(e.target.value)} autoFocus />
          </label>

          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(200px, 1fr))', gap: 12 }}>
            <label className="form-field">
              <span>{t('view.vault.entry.template')}</span>
              <select value={templateId ?? ''} onChange={(e) => chooseTemplate(e.target.value ? Number(e.target.value) : null)} style={input}>
                <option value="">{t('view.vault.entry.no-template')}</option>
                {templates.map((tm) => <option key={tm.id} value={tm.id}>{tm.name}</option>)}
              </select>
            </label>
            <label className="form-field">
              <span>{t('view.vault.entry.folder')}</span>
              <select value={folder} onChange={(e) => setFolder(Number(e.target.value))} style={input}>
                {folders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
              </select>
            </label>
          </div>

          {fields.map((f, i) => {
            const shown = !f.secret || reveal.has(i)
            const strength = strengths[i]
            return (
              <div key={i} className="form-field">
                {/* A template's field is named like every other field here; only the user's own field has a name to type. */}
                {f.custom ? (
                  <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
                    <input
                      type="text"
                      value={f.name}
                      placeholder={t('view.vault.entry.field-name')}
                      onChange={(e) => update(i, { name: e.target.value })}
                      aria-label={t('view.vault.entry.field-name')}
                      style={{ minWidth: 0 }}
                    />
                    <label className="form-check" title={t('view.vault.entry.secret-hint')}>
                      <input type="checkbox" checked={f.secret} onChange={(e) => update(i, { secret: e.target.checked })} />
                      <span>{t('view.vault.entry.secret')}</span>
                    </label>
                    <button type="button" className="btn btn-ghost btn-mini" onClick={() => removeField(i)} aria-label={t('view.vault.entry.remove-field')} title={t('view.vault.entry.remove-field')}>×</button>
                  </div>
                ) : (
                  <span>{f.name}</span>
                )}
                <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                  <input
                    type={shown ? 'text' : 'password'}
                    autoComplete="off"
                    value={f.value}
                    placeholder={f.custom ? t('view.vault.entry.field-value') : undefined}
                    aria-label={f.name || t('view.vault.entry.field-value')}
                    onChange={(e) => update(i, { value: e.target.value })}
                    style={{ flex: '1 1 200px', minWidth: 0 }}
                  />
                  {f.secret && (
                    <>
                      <button type="button" className="btn btn-ghost btn-mini" onClick={() => toggleReveal(i)}>{shown ? t('view.vault.hide') : t('view.vault.show')}</button>
                      <button type="button" className="btn btn-ghost btn-mini" onClick={() => setGeneratorFor(i)}>{t('view.vault.entry.generate')}</button>
                    </>
                  )}
                  {existing && (
                    <button type="button" className="btn btn-ghost btn-mini" onClick={() => copySecret(f.value)} disabled={!f.value}>{t('view.vault.copy')}</button>
                  )}
                </div>
                {strength !== undefined && isPasswordLike(f) && f.value && (
                  <div className={`chip ${STRENGTH_LABEL[strength].chip}`} style={{ alignSelf: 'flex-start' }}>{STRENGTH_LABEL[strength].label}</div>
                )}
              </div>
            )
          })}
          <button type="button" className="btn btn-ghost btn-mini" style={{ alignSelf: 'flex-start' }} onClick={() => setFields((prev) => [...prev, { name: '', value: '', secret: false, custom: true }])}>
            {t('view.vault.entry.add-field')}
          </button>

          <label className="form-field">
            <span>{fields.length === 0 ? t('view.vault.note.content') : t('view.vault.entry.notes')}</span>
            <textarea value={notes} onChange={(e) => setNotes(e.target.value)} rows={fields.length === 0 ? 10 : 4} style={{ resize: 'vertical', fontFamily: 'inherit' }} />
          </label>
          <label className="form-field">
            <span>{t('view.vault.entry.tags')}</span>
            <input type="text" value={tags} onChange={(e) => setTags(e.target.value)} placeholder={t('view.vault.entry.tags-hint')} />
          </label>

          {holdsSecondFactor(fields) && <div className="form-warning">{t('view.vault.entry.second-factor')}</div>}
          {error && <div className="form-warning">{error}</div>}
        </div>

        <div style={{ display: 'flex', gap: 10, marginTop: 16 }}>
          <button className="btn btn-ghost" onClick={onClose} disabled={busy}>{t('common.cancel')}</button>
          <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={save} disabled={busy}>{busy ? t('view.vault.saving') : t('view.vault.save')}</button>
        </div>
      </Modal>

      {generatorFor !== null && <PasswordGenerator onClose={() => setGeneratorFor(null)} onUse={(pw) => update(generatorFor, { value: pw })} />}
    </>
  )
}
