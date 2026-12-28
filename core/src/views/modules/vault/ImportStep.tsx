import { useMemo, useState } from 'react'
import { t } from '../../../i18n'
import { fold } from './common'
import type { FolderOption } from './EntryForm'

/** What the file holds, as modules/vault/src/transfer.rs `import_preview` sends it: never a password. */
export interface ImportPreview {
  folder: string
  entries: { title: string; username: string | null; folder: string }[]
}

/** Where it goes: `import_file` takes these beside the path. */
export interface ImportPlan {
  to: { new: string } | { folder: number }
  moves: [number, number][]
  expect: number
}

interface Props {
  preview: ImportPreview
  folders: FolderOption[]
  rootId: number
  busy: boolean
  onImport: (plan: ImportPlan) => void
  onCancel: () => void
}

type Target = 'main' | 'new' | 'other'

/** Between picking the file and importing it: a place for everything, and another one for the entries picked out. */
export function ImportStep({ preview, folders, rootId, busy, onImport, onCancel }: Props) {
  const others = folders.filter((f) => f.id !== rootId)
  const [target, setTarget] = useState<Target>('new')
  const [name, setName] = useState(preview.folder)
  const [other, setOther] = useState(others[0]?.id ?? rootId)
  const [moves, setMoves] = useState<Record<number, number>>({})
  const [picked, setPicked] = useState<Set<number>>(new Set())
  const [query, setQuery] = useState('')

  const shown = useMemo(() => {
    const q = fold(query.trim())
    return preview.entries.map((e, i) => ({ ...e, i })).filter((e) => !q || fold(`${e.title} ${e.username ?? ''} ${e.folder}`).includes(q))
  }, [preview, query])
  const allShown = shown.length > 0 && shown.every((e) => picked.has(e.i))
  const labelOf = (id: number) => folders.find((f) => f.id === id)?.label ?? ''

  function pick(ids: number[], on: boolean) {
    const touched = new Set(ids)
    setPicked((prev) => new Set(on ? [...prev, ...ids] : [...prev].filter((i) => !touched.has(i))))
  }

  /** `id` null: back with the rest. */
  function send(id: number | null) {
    setMoves((prev) => {
      const rest = Object.fromEntries(Object.entries(prev).filter(([i]) => !picked.has(Number(i))))
      return id === null ? rest : { ...rest, ...Object.fromEntries([...picked].map((i) => [i, id])) }
    })
    setPicked(new Set())
  }

  const submit = () =>
    onImport({
      to: target === 'new' ? { new: name } : { folder: target === 'main' ? rootId : other },
      moves: Object.entries(moves).map(([i, id]): [number, number] => [Number(i), id]),
      expect: preview.entries.length,
    })

  const targets: [Target, string][] = [
    ['new', t('view.vault.import.to-new')],
    ['main', t('view.vault.import.to-main')],
    ...(others.length ? [['other', t('view.vault.import.to-other')] as [Target, string]] : []),
  ]
  const moved = Object.keys(moves).length

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
      <div className="form-field">
        <span>{t('view.vault.import.where', { n: preview.entries.length })}</span>
        <div className="diskmap-viewtabs" style={{ alignSelf: 'flex-start' }} role="radiogroup" aria-label={t('view.vault.import.where', { n: preview.entries.length })}>
          {targets.map(([id, label]) => (
            <button key={id} role="radio" aria-checked={target === id} className={`diskmap-viewtab ${target === id ? 'active' : ''}`} onClick={() => setTarget(id)}>{label}</button>
          ))}
        </div>
        {target === 'new' && <input type="text" value={name} onChange={(e) => setName(e.target.value)} aria-label={t('view.vault.folder-name')} />}
        {target === 'other' && (
          <select value={other} onChange={(e) => setOther(Number(e.target.value))} aria-label={t('view.vault.folder.label')}>
            {others.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
          </select>
        )}
        <div style={{ fontSize: 12, color: 'var(--muted)' }}>{target === 'new' ? t('view.vault.import.note-new') : t('view.vault.import.note-mixed')}</div>
      </div>

      <div className="form-field">
        <span>{t('view.vault.import.except')}</span>
        <div style={{ fontSize: 12, color: 'var(--muted)' }}>{t('view.vault.import.except-note')}</div>
        <input type="text" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t('view.vault.import.filter')} aria-label={t('view.vault.import.filter')} />
        <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap', minHeight: 36 }}>
          <label style={{ display: 'flex', gap: 8, alignItems: 'center', fontSize: 13, cursor: 'pointer', flex: 1, minWidth: 160 }}>
            <input type="checkbox" checked={allShown} disabled={shown.length === 0} onChange={(e) => pick(shown.map((s) => s.i), e.target.checked)} />
            {picked.size ? t('view.vault.import.picked', { n: picked.size }) : t('view.vault.import.pick-all')}
          </label>
          {/* Value stays "": choosing a folder is an action on the picked entries, not a state. */}
          <select value="" disabled={picked.size === 0} onChange={(e) => send(e.target.value === 'rest' ? null : Number(e.target.value))} aria-label={t('view.vault.import.send')}>
            <option value="" disabled>{t('view.vault.import.send')}</option>
            <option value="rest">{t('view.vault.import.with-rest')}</option>
            {folders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
          </select>
        </div>
        <div className="clean-list" style={{ maxHeight: 260, overflowY: 'auto', marginBottom: 0 }}>
          {shown.map((e) => (
            <label key={e.i} className={`glass clean-row ${picked.has(e.i) ? 'checked' : ''}`}>
              <input type="checkbox" checked={picked.has(e.i)} onChange={(ev) => pick([e.i], ev.target.checked)} />
              <span className="cr-path">
                {e.title}
                {e.username && <span style={{ color: 'var(--dim)' }}> · {e.username}</span>}
              </span>
              {e.i in moves ? <span className="cr-files" style={{ color: 'var(--ink)' }}>→ {labelOf(moves[e.i])}</span> : e.folder && <span className="cr-files">{e.folder}</span>}
            </label>
          ))}
          {shown.length === 0 && <div className="empty-state" style={{ padding: 16 }}>{t('view.vault.search-none')}</div>}
        </div>
      </div>

      <div style={{ display: 'flex', gap: 10, alignItems: 'center' }}>
        <button className="btn btn-ghost" onClick={onCancel} disabled={busy}>{t('common.cancel')}</button>
        <span style={{ flex: 1, fontSize: 12, color: 'var(--muted)' }}>{moved > 0 && t('view.vault.import.moved', { n: moved })}</span>
        <button className="btn btn-primary" onClick={submit} disabled={busy || (target === 'new' && !name.trim())}>
          {busy ? t('view.vault.wait') : t('view.vault.import.submit', { n: preview.entries.length })}
        </button>
      </div>
    </div>
  )
}
