import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Modal } from '../../../components/Modal'
import { confirmAction } from '../../../components/confirm'
import { t } from '../../../i18n'
import { formatBytes } from '../TempCleanView'
import { vaultCall, vaultPick } from '../vaultApi'
import { copySecret, formatDate, message, ModalHead, type Part, vaultCopy } from './common'
import { SshSave } from './Ssh'
import type { AttachmentInfo, EntryDetail, HistoryItem } from './types'

interface Props {
  id: number
  folderLabel: (id: number) => string
  onClose: () => void
  onEdit: (entry: EntryDetail) => void
  /** The entry changed in a way the list shows: favourite, trash. */
  onChanged: () => void
  /** Its contents alone, for a `SidePane`, instead of a window over the list. */
  inline?: boolean
}

function Secret({ value, shown }: { value: string; shown: boolean }) {
  return <>{shown ? value || '—' : '•'.repeat(Math.min(value.length, 16) || 8)}</>
}

export function EntryDetailModal({ id, folderLabel, onClose, onEdit, onChanged, inline }: Props) {
  const [entry, setEntry] = useState<EntryDetail | null>(null)
  const [reveal, setReveal] = useState<Set<string>>(new Set())
  /** Secrets asked for one at a time (the entry comes with them blank), keyed "f:<field>" or "notes". */
  const [values, setValues] = useState<Record<string, string>>({})
  const [history, setHistory] = useState<HistoryItem[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [adding, setAdding] = useState(false)

  useEffect(() => {
    vaultCall<EntryDetail>({ cmd: 'get_entry', id }).then(setEntry).catch((e) => setError(message(e)))
  }, [id])

  function toggle(key: string) {
    setReveal((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
  }

  async function toggleSecret(key: string, part: Part) {
    if (key in values) return setValues((v) => Object.fromEntries(Object.entries(v).filter(([k]) => k !== key)))
    try {
      const value = await vaultCall<string>({ cmd: 'reveal', id, part })
      setValues((v) => ({ ...v, [key]: value }))
    } catch (e) {
      setError(message(e))
    }
  }

  async function copy(part: Part) {
    try {
      await vaultCopy(id, part)
    } catch (e) {
      setError(message(e))
    }
  }

  /** Ctrl+C on a shown secret copies it the counted way, cleared after 30 s, not through the page. */
  const copyKeys = (part: Part) => (e: React.ClipboardEvent) => {
    e.preventDefault()
    copy(part)
  }

  async function edit() {
    try {
      onEdit(await vaultCall<EntryDetail>({ cmd: 'edit_entry', id }))
    } catch (e) {
      setError(message(e))
    }
  }

  async function act(action: () => Promise<unknown>, close: boolean) {
    try {
      await action()
      onChanged()
      if (close) onClose()
    } catch (e) {
      setError(message(e))
    }
  }

  const toggleFavorite = () =>
    act(async () => {
      if (!entry) return
      await vaultCall<boolean>({ cmd: 'set_favorite', id, favorite: !entry.favorite })
      setEntry({ ...entry, favorite: !entry.favorite })
    }, false)
  const toTrash = () => act(() => vaultCall<boolean>({ cmd: 'delete_entry', id }), true)
  const restore = () => act(() => vaultCall<boolean>({ cmd: 'restore_entry', id }), true)
  async function purge() {
    if (await confirmAction(t('view.vault.trash.confirm-purge'))) act(() => vaultCall<boolean>({ cmd: 'purge_entry', id }), true)
  }

  async function addFile() {
    setError(null)
    setNotice(null)
    try {
      const file = await vaultPick({ write: false, title: t('view.vault.attach.add') })
      if (!file) return
      setAdding(true)
      const info = await vaultCall<AttachmentInfo>({ cmd: 'add_attachment', entry_id: id, path: file.token })
      setEntry((e) => e && { ...e, attachments: [...e.attachments, info] })
    } catch (e) {
      setError(message(e))
    } finally {
      setAdding(false)
    }
  }

  async function saveFile(a: AttachmentInfo) {
    setError(null)
    setNotice(null)
    try {
      const file = await vaultPick({ write: true, title: t('view.vault.attach.save'), fileName: a.name })
      if (!file) return
      await vaultCall<boolean>({ cmd: 'save_attachment', id: a.id, path: file.token })
      setNotice(t('view.vault.attach.saved', { name: a.name }))
    } catch (e) {
      setError(message(e))
    }
  }

  async function removeFile(a: AttachmentInfo) {
    if (!(await confirmAction(t('view.vault.attach.confirm-delete', { name: a.damaged ? t('view.vault.damaged.file') : a.name })))) return
    try {
      await vaultCall<boolean>({ cmd: 'delete_attachment', id: a.id })
      setEntry((e) => e && { ...e, attachments: e.attachments.filter((x) => x.id !== a.id) })
    } catch (e) {
      setError(message(e))
    }
  }

  async function showHistory() {
    try {
      setHistory(await vaultCall<HistoryItem[]>({ cmd: 'entry_history', id }))
    } catch (e) {
      setError(message(e))
    }
  }

  const body = (
    <>
      {error && <div className="form-warning">{error}</div>}
      {!entry && !error && <div className="glass empty-state">{t('view.vault.detail.decrypting')}</div>}
      {entry && (
        <div className="vault-detail">
          <ModalHead title={entry.title} onClose={onClose} />
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center', fontSize: 12, color: 'var(--muted)', marginTop: -6 }}>
            {!entry.deleted_at && (
              <button className="btn btn-ghost btn-mini" onClick={toggleFavorite} aria-pressed={entry.favorite}>
                {entry.favorite ? `★ ${t('view.vault.detail.favorite-on')}` : `☆ ${t('view.vault.detail.favorite-off')}`}
              </button>
            )}
            <span>{folderLabel(entry.folder_id)}</span>
            {entry.tags.map((tag) => <span key={tag} className="chip os">#{tag}</span>)}
          </div>
          {entry.deleted_at && <div className="form-warning">{t('view.vault.detail.in-trash', { date: formatDate(entry.deleted_at) })}</div>}

          {entry.fields.map((f) => {
            const masked = entry.hidden.includes(f.name)
            const key = `f:${f.name}`
            const part = { field: f.name }
            const shown = !masked || key in values
            return (
              <div key={f.name} className="form-field">
                <span>{f.name}</span>
                <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                  <span className="mono form-preview" onCopy={masked ? copyKeys(part) : undefined} style={{ flex: 1, minWidth: 0, padding: '8px 12px', color: 'var(--ink)', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>
                    <Secret value={values[key] ?? f.value} shown={shown} />
                  </span>
                  {masked && <button className="btn btn-ghost btn-mini" onClick={() => toggleSecret(key, part)}>{shown ? t('view.vault.hide') : t('view.vault.show')}</button>}
                  <button className="btn btn-ghost btn-mini" onClick={() => (masked ? copy(part) : copySecret(f.value))} disabled={!masked && !f.value}>{t('view.vault.copy')}</button>
                </div>
                {f.secret && f.changed && <div style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.detail.changed', { date: formatDate(f.changed) })}</div>}
              </div>
            )
          })}

          {!entry.deleted_at && entry.ssh && <SshSave id={id} />}

          {(entry.notes || entry.notes_hidden) && (
            <div className="form-field">
              <span>{entry.note ? t('view.vault.note.content') : t('view.vault.entry.notes')}</span>
              <div style={{ display: 'flex', gap: 6, alignItems: 'flex-start' }}>
                <div className="form-preview" onCopy={entry.notes_hidden ? copyKeys('notes') : undefined} style={{ flex: 1, whiteSpace: 'pre-wrap', color: 'var(--ink)' }}>
                  <Secret value={values.notes ?? entry.notes} shown={!entry.notes_hidden || 'notes' in values} />
                </div>
                {entry.notes_hidden && <button className="btn btn-ghost btn-mini" onClick={() => toggleSecret('notes', 'notes')}>{'notes' in values ? t('view.vault.hide') : t('view.vault.show')}</button>}
                <button className="btn btn-ghost btn-mini" onClick={() => (entry.notes_hidden ? copy('notes') : copySecret(entry.notes))}>{t('view.vault.copy')}</button>
              </div>
            </div>
          )}

          {(!entry.deleted_at || entry.attachments.length > 0) && (
            <div className="form-field">
              <span>{t('view.vault.attach.title')}</span>
              {entry.attachments.map((a) => (
                <div key={a.id} style={{ display: 'flex', gap: 6, alignItems: 'center', fontSize: 13 }}>
                  <div className="mono form-preview" style={{ flex: 1, minWidth: 0, padding: '6px 10px', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', color: a.damaged ? 'var(--critical)' : 'var(--ink)' }} title={a.name}>
                    {a.damaged ? t('view.vault.damaged.file') : a.name}
                  </div>
                  <div style={{ color: 'var(--dim)', minWidth: 64, textAlign: 'right' }}>{formatBytes(a.size)}</div>
                  {!a.damaged && <button className="btn btn-ghost btn-mini" onClick={() => saveFile(a)}>{t('view.vault.attach.save')}</button>}
                  {!entry.deleted_at && (
                    <button className="btn btn-ghost btn-mini" style={{ color: 'var(--critical)' }} onClick={() => removeFile(a)} aria-label={t('view.vault.attach.remove', { name: a.name })}>×</button>
                  )}
                </div>
              ))}
              {!entry.deleted_at && (
                <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
                  <button className="btn btn-ghost btn-mini" onClick={addFile} disabled={adding}>{adding ? t('view.vault.attach.adding') : t('view.vault.attach.add')}</button>
                  <div style={{ fontSize: 12, color: 'var(--dim)' }}>{t('view.vault.attach.note')}</div>
                </div>
              )}
              {notice && <div style={{ fontSize: 12, color: 'var(--muted)' }}>{notice}</div>}
            </div>
          )}

          {entry.history > 0 && (
            <div className="form-field">
              {history === null ? (
                <button className="btn btn-ghost btn-mini" style={{ alignSelf: 'flex-start' }} onClick={showHistory}>{t('view.vault.history.show', { n: entry.history })}</button>
              ) : (
                <>
                  <span>{t('view.vault.history.title')}</span>
                  {history.map((h, i) => {
                    const key = `history-${i}`
                    return (
                      <div key={key} style={{ display: 'flex', gap: 6, alignItems: 'center', fontSize: 13 }}>
                        <span style={{ color: 'var(--muted)', minWidth: 96 }}>{formatDate(h.replaced_at)}</span>
                        <span className="mono form-preview" style={{ flex: 1, padding: '6px 10px' }}>
                          <span style={{ color: 'var(--dim)' }}>{h.field}: </span>
                          <Secret value={h.value} shown={reveal.has(key)} />
                        </span>
                        <button className="btn btn-ghost btn-mini" onClick={() => toggle(key)}>{reveal.has(key) ? t('view.vault.hide') : t('view.vault.show')}</button>
                        <button className="btn btn-ghost btn-mini" onClick={() => copySecret(h.value)}>{t('view.vault.copy')}</button>
                      </div>
                    )
                  })}
                </>
              )}
            </div>
          )}

          <div style={{ fontSize: 12, color: 'var(--dim)' }}>
            {t('view.vault.detail.dates', { created: formatDate(entry.created), updated: formatDate(entry.updated) })}
          </div>

          <div className="vault-detail__actions">
            {entry.deleted_at ? (
              <>
                <button className="btn btn-ghost" onClick={purge} style={{ color: 'var(--critical)' }}>{t('view.vault.trash.purge')}</button>
                <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={restore}>{t('view.vault.trash.restore')}</button>
              </>
            ) : (
              <>
                <button className="btn btn-ghost" onClick={toTrash} style={{ color: 'var(--critical)' }}>{t('view.vault.detail.delete')}</button>
                <button className="btn btn-primary" style={{ marginLeft: 'auto' }} onClick={edit}>{t('view.vault.detail.edit')}</button>
              </>
            )}
          </div>
        </div>
      )}
    </>
  )
  if (inline) return body
  return <Modal onClose={onClose} style={{ maxWidth: 560, maxHeight: '90vh', overflowY: 'auto' }}>{body}</Modal>
}

const PANE_MIN = 320

/**
 * The column beside the list, reaching to the bottom of whatever scrolls the
 * page. Measured, because each world puts something else above it.
 */
export function SidePane({ children, empty }: { children: ReactNode; empty?: boolean }) {
  const ref = useRef<HTMLDivElement>(null)

  useLayoutEffect(() => {
    const pane = ref.current
    const split = pane?.parentElement
    if (!pane || !split) return
    let page = split.parentElement
    while (page && !/auto|scroll/.test(getComputedStyle(page).overflowY)) page = page.parentElement
    const view = page ?? document.documentElement

    function fit() {
      if (!pane || !split) return
      // Rects may be scaled by the interface zoom; the style is not.
      const zoom = split.getBoundingClientRect().width / split.offsetWidth || 1
      const top = view.getBoundingClientRect().top
      const bottom = top + view.clientHeight * zoom - parseFloat(getComputedStyle(view).paddingBottom) * zoom
      const start = split.getBoundingClientRect().top + parseFloat(getComputedStyle(pane).marginTop) * zoom
      const unscrolled = (bottom - start - view.scrollTop * zoom) / zoom
      const visible = (bottom - Math.max(start, top)) / zoom
      // Never past the end of the list: a pane that made the page longer would grow with every scroll.
      const list = (split.firstElementChild as HTMLElement).offsetHeight - parseFloat(getComputedStyle(pane).marginTop)
      pane.style.height = `${Math.max(PANE_MIN, Math.min(visible, Math.max(unscrolled, list)))}px`
    }

    fit()
    const sizes = new ResizeObserver(fit)
    sizes.observe(view)
    sizes.observe(split.firstElementChild as HTMLElement)
    view.addEventListener('scroll', fit, { passive: true })
    return () => {
      sizes.disconnect()
      view.removeEventListener('scroll', fit)
    }
  }, [])

  return <div ref={ref} className={`glass vault-pane ${empty ? 'vault-pane--empty' : ''}`}>{children}</div>
}
