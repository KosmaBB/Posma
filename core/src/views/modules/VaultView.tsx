import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Preparing } from '../../components/Preparing'
import { Modal } from '../../components/Modal'
import { confirmAction } from '../../components/confirm'
import { t } from '../../i18n'
import { onVaultLocked, vaultCall, vaultStart, vaultTouch } from './vaultApi'
import { AccessLogModal, AlarmModal } from './vault/AccessLog'
import { SecurityAuditModal } from './vault/Audit'
import { copySecret, CopyNotice, fold, formatDate, message, ModalHead, PinInput, pinOk, publicKeyOf, vaultCopy } from './vault/common'
import { DataModal } from './vault/DataModal'
import { EntryDetailModal, SidePane } from './vault/EntryDetail'
import { EntryForm, type FolderOption } from './vault/EntryForm'
import { QuickSettingsModal } from './vault/Quick'
import { BrowserSettingsModal } from './vault/Browser'
import { SshKeyModal } from './vault/Ssh'
import { RecoveryCodeModal } from './vault/RecoveryCode'
import { TemplatesModal } from './vault/Templates'
import { PasswordGenerator } from './vault/Generator'
import { Menu, type MenuItem } from './vault/Menu'
import { KIND_LABEL, KINDS, loadLayout, saveLayout, TILE, VIEWS, Wallet, type WalletLayout } from './vault/Wallet'
import { TwoFactorModal } from './vault/TwoFactor'
import type { EntryDetail, EntryKind, FolderInfo, Structure, TemplateInfo, VaultStatus } from './vault/types'
import { UnlockOrCreate } from './vault/Unlock'

/** How often activity in the vault tells the core it is in use; the core locks after 5 idle minutes. */
const TOUCH_EVERY_MS = 30 * 1000
const RECENT_COUNT = 20
const ROOT_FOLDER = 1
/** The vault's own template names (modules/vault/src/store.rs DEFAULT_TEMPLATES). */
const CARD_TEMPLATE = 'Karta kredytowa'
const IDENTITY_TEMPLATE = 'Tożsamość'

type Phase = 'loading' | 'create' | 'locked' | 'unlocked' | 'error'

export function VaultView() {
  const [phase, setPhase] = useState<Phase>('loading')
  const [status, setStatus] = useState<VaultStatus | null>(null)
  const [askRecovery, setAskRecovery] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const refreshStatus = useCallback(async () => {
    try {
      await vaultStart()
      const next = await vaultCall<VaultStatus>({ cmd: 'status' })
      setStatus(next)
      setPhase(!next.initialized ? 'create' : next.unlocked ? 'unlocked' : 'locked')
    } catch (e) {
      setError(message(e))
      setPhase('error')
    }
  }, [])

  useEffect(() => {
    refreshStatus()
  }, [refreshStatus])
  // Locked by hand, after 5 idle minutes, with the system, by the theft guard, or from the quick window.
  useEffect(() => onVaultLocked(refreshStatus), [refreshStatus])

  // Leaving the vault's page locks it. Only an open vault: StrictMode's trial unmount comes while it still loads.
  const open = useRef(false)
  useEffect(() => {
    open.current = phase === 'unlocked'
  }, [phase])
  useEffect(
    () => () => {
      if (open.current) vaultCall<boolean>({ cmd: 'lock' }).catch(() => {})
    },
    [],
  )

  const ready = (created: boolean) => {
    setAskRecovery(created)
    refreshStatus()
  }

  let body
  if (phase === 'loading') body = <Preparing title={t('view.vault.loading.title')} note={t('view.vault.loading.note')} />
  else if (phase === 'error') body = <div className="glass empty-state" style={{ color: 'var(--critical)' }}>{t('view.vault.error', { error: error ?? '' })}</div>
  else if (phase === 'create' || phase === 'locked')
    body = <UnlockOrCreate key={phase} mode={phase === 'create' ? 'create' : 'unlock'} hasRecovery={!!status?.recovery} alarm={!!status?.alarm} codeNeeded={!!status?.code_needed} onReady={ready} onReset={refreshStatus} />
  else
    body = (
      <VaultMain
        recoverySet={!!status?.recovery}
        askRecovery={askRecovery}
        alarm={!!status?.alarm}
        onRecoveryChanged={() => {
          setAskRecovery(false)
          refreshStatus()
        }}
        onLocked={refreshStatus}
      />
    )
  return (
    <>
      {body}
      <CopyNotice />
    </>
  )
}

// ------------------------------------------------------------------ helpers

/** Each folder's name with its parents', the main folder left out: "Import: Bitwarden / Finanse". */
function folderLabels(folders: FolderInfo[]): FolderOption[] {
  const byId = new Map(folders.map((f) => [f.id, f]))
  const label = (f: FolderInfo): string => {
    const parent = f.parent_id === null ? undefined : byId.get(f.parent_id)
    return parent && parent.parent_id !== null ? `${label(parent)} / ${f.name}` : f.name
  }
  const root = folders.filter((f) => f.parent_id === null).map((f) => ({ id: f.id, label: f.name }))
  const rest = folders.filter((f) => f.parent_id !== null).map((f) => ({ id: f.id, label: label(f) }))
  return [...root, ...rest.sort((a, b) => a.label.localeCompare(b.label))]
}

/** Where the list looks; what sort of entry is the tabs' business (`kindTab`). */
type Filter = { kind: 'all' } | { kind: 'folder'; id: number } | { kind: 'favorites' } | { kind: 'recent' } | { kind: 'trash' }

type Dialog =
  | { kind: 'detail'; id: number }
  | { kind: 'edit'; entry: EntryDetail | null; note?: boolean; template?: string }
  | { kind: 'generator' }
  | { kind: 'audit' }
  | { kind: 'templates' }
  | { kind: 'data' }
  | { kind: 'pin' }
  | { kind: 'nuke' }
  | { kind: 'two-factor' }
  | { kind: 'recovery'; replacing: boolean }
  | { kind: 'quick' }
  | { kind: 'browser' }
  | { kind: 'ssh' }
  | { kind: 'log' }
  | { kind: 'alarm' }
  | null

// ---------------------------------------------------------------- main view

interface MainProps {
  recoverySet: boolean
  askRecovery: boolean
  /** The theft guard locked the vault: show what left, first thing. */
  alarm: boolean
  onRecoveryChanged: () => void
  onLocked: () => void
}

function VaultMain({ recoverySet, askRecovery, alarm, onRecoveryChanged, onLocked }: MainProps) {
  const [structure, setStructure] = useState<Structure | null>(null)
  const [templates, setTemplates] = useState<TemplateInfo[]>([])
  const [filter, setFilter] = useState<Filter>({ kind: 'all' })
  const [kindTab, setKindTab] = useState<EntryKind | null>(null)
  const [query, setQuery] = useState('')
  const [layout, setLayout] = useState<WalletLayout>(loadLayout)
  /** The entry open beside the list, in the split view. */
  const [selected, setSelected] = useState<number | null>(null)
  const [dialog, setDialog] = useState<Dialog>(askRecovery ? { kind: 'recovery', replacing: false } : alarm ? { kind: 'alarm' } : null)
  const [folderDraft, setFolderDraft] = useState<{ mode: 'new' | 'rename'; name: string } | null>(null)
  const [error, setError] = useState<string | null>(null)

  const load = useCallback(async () => {
    try {
      const [s, tm] = await Promise.all([vaultCall<Structure>({ cmd: 'list_structure' }), vaultCall<TemplateInfo[]>({ cmd: 'list_templates' })])
      // shortcut: a vault sidecar older than 0.2.0 sends no `kind`; drop once 0.2.0 is the oldest in use.
      setStructure({ ...s, entries: s.entries.map((e) => (e.kind ? e : { ...e, kind: e.ssh ? 'ssh' : e.note ? 'note' : 'login' })) })
      setTemplates(tm)
    } catch (e) {
      setError(message(e))
    }
  }, [])

  useEffect(() => {
    load()
  }, [load])

  const doLock = useCallback(async () => {
    await vaultCall<boolean>({ cmd: 'lock' }).catch(() => {})
    onLocked()
  }, [onLocked])

  // Reading or typing counts as use; elsewhere in the app it does not.
  useEffect(() => {
    let last = 0
    function active() {
      if (Date.now() - last < TOUCH_EVERY_MS) return
      last = Date.now()
      vaultTouch()
    }
    window.addEventListener('mousemove', active)
    window.addEventListener('keydown', active)
    return () => {
      window.removeEventListener('mousemove', active)
      window.removeEventListener('keydown', active)
    }
  }, [])

  function changeLayout(change: Partial<WalletLayout>) {
    const next = { ...layout, ...change }
    setLayout(next)
    saveLayout(next)
  }

  async function attempt(action: () => Promise<unknown>) {
    setError(null)
    try {
      await action()
      await load()
    } catch (e) {
      setError(message(e))
    }
  }

  const folders = useMemo(() => folderLabels(structure?.folders ?? []), [structure])
  const folderLabel = useCallback((id: number) => folders.find((f) => f.id === id)?.label ?? '', [folders])
  const currentFolder = filter.kind === 'folder' ? filter.id : ROOT_FOLDER

  const visible = useMemo(() => {
    const entries = structure?.entries ?? []
    const q = fold(query.trim())
    if (q) return entries.filter((e) => fold([e.title, e.username ?? '', e.url ?? '', ...e.tags].join(' ')).includes(q))
    if (filter.kind === 'favorites') return entries.filter((e) => e.favorite)
    if (filter.kind === 'recent') return entries.filter((e) => e.last_used).sort((a, b) => (b.last_used ?? 0) - (a.last_used ?? 0)).slice(0, RECENT_COUNT)
    if (filter.kind === 'all') return entries
    if (filter.kind === 'folder') return entries.filter((e) => e.folder_id === filter.id)
    return []
  }, [structure, query, filter])

  async function copyPublic(id: number) {
    await attempt(async () => {
      const key = publicKeyOf((await vaultCall<EntryDetail>({ cmd: 'get_entry', id })).fields)
      if (key) await copySecret(key)
    })
  }

  const copyPassword = (id: number) => attempt(() => vaultCopy(id, 'password'))

  const saveFolder = () =>
    attempt(async () => {
      if (!folderDraft?.name.trim()) return
      if (folderDraft.mode === 'new') {
        const id = await vaultCall<number>({ cmd: 'add_folder', name: folderDraft.name, parent_id: currentFolder })
        setFilter({ kind: 'folder', id })
      } else {
        await vaultCall<boolean>({ cmd: 'rename_folder', id: currentFolder, name: folderDraft.name })
      }
      setFolderDraft(null)
    })

  async function deleteFolder() {
    if (!(await confirmAction(t('view.vault.folder.confirm-delete', { name: folderLabel(currentFolder) })))) return
    await attempt(() => vaultCall<boolean>({ cmd: 'delete_folder', id: currentFolder }))
    setFilter({ kind: 'all' })
  }

  async function emptyTrash() {
    if (await confirmAction(t('view.vault.trash.confirm-empty'))) await attempt(() => vaultCall<number>({ cmd: 'empty_trash' }))
  }

  const tabClass = (active: boolean) => `diskmap-viewtab ${active ? 'active' : ''}`
  const trash = structure?.trash ?? []
  const plainButton = { background: 'none', border: 'none', color: 'inherit', font: 'inherit', textAlign: 'left', cursor: 'pointer', padding: 0 } as const

  const counts = useMemo(() => Object.fromEntries(KINDS.map((k) => [k, visible.filter((e) => e.kind === k).length])) as Record<EntryKind, number>, [visible])
  // A tab whose last entry went (or that another folder lacks) falls back to everything.
  const activeTab = kindTab && counts[kindTab] ? kindTab : null
  const shown = activeTab ? visible.filter((e) => e.kind === activeTab) : visible
  const split = layout.view === 'split'
  const beside = split ? shown.find((e) => e.id === selected) : undefined
  const mixed = !!query || filter.kind !== 'folder'

  const where = (f: Filter, label: string): MenuItem => ({
    label,
    current: JSON.stringify(f) === JSON.stringify(filter),
    onSelect: () => {
      setFilter(f)
      setQuery('')
    },
  })
  const whereLabel =
    filter.kind === 'folder'
      ? folderLabel(filter.id)
      : filter.kind === 'favorites'
        ? t('view.vault.filter.favorites')
        : filter.kind === 'recent'
          ? t('view.vault.filter.recent')
          : filter.kind === 'trash'
            ? t('view.vault.filter.trash', { n: trash.length })
            : t('view.vault.folder.all')
  const folderItems: MenuItem[] = [
    where({ kind: 'all' }, t('view.vault.folder.all')),
    where({ kind: 'favorites' }, `★ ${t('view.vault.filter.favorites')}`),
    where({ kind: 'recent' }, t('view.vault.filter.recent')),
    { separator: true },
    ...folders.map((f) => where({ kind: 'folder', id: f.id }, f.label)),
    { separator: true },
    where({ kind: 'trash' }, t('view.vault.filter.trash', { n: trash.length })),
    { separator: true },
    { label: t('view.vault.folder.new'), onSelect: () => setFolderDraft({ mode: 'new', name: '' }) },
    ...(filter.kind === 'folder' && currentFolder !== ROOT_FOLDER
      ? [
          { label: t('view.vault.folder.rename'), onSelect: () => setFolderDraft({ mode: 'rename', name: structure?.folders.find((f) => f.id === currentFolder)?.name ?? '' }) },
          { label: t('view.vault.folder.delete'), onSelect: deleteFolder, danger: true },
        ]
      : []),
  ]
  const open = (d: Dialog) => () => setDialog(d)
  const newItems: MenuItem[] = [
    { label: t('view.vault.new.login'), onSelect: open({ kind: 'edit', entry: null }) },
    { label: t('view.vault.new.card'), onSelect: open({ kind: 'edit', entry: null, template: CARD_TEMPLATE }) },
    { label: t('view.vault.new.identity'), onSelect: open({ kind: 'edit', entry: null, template: IDENTITY_TEMPLATE }) },
    { label: t('view.vault.new.note'), onSelect: open({ kind: 'edit', entry: null, note: true }) },
    { label: t('view.vault.new.ssh'), onSelect: open({ kind: 'ssh' }) },
  ]
  const moreItems: MenuItem[] = [
    { group: t('view.vault.menu.security') },
    { label: t('view.vault.audit.title'), onSelect: open({ kind: 'audit' }) },
    { label: t('view.vault.log.title'), onSelect: open({ kind: 'log' }) },
    { label: t('view.vault.change-pin.title'), onSelect: open({ kind: 'pin' }) },
    { label: t('view.vault.two-factor.title'), onSelect: open({ kind: 'two-factor' }) },
    { group: t('view.vault.menu.connections') },
    { label: t('view.vault.quick.button'), onSelect: open({ kind: 'quick' }) },
    { label: t('view.vault.browser.button'), onSelect: open({ kind: 'browser' }) },
    { group: t('view.vault.menu.data') },
    { label: t('view.vault.data.title'), onSelect: open({ kind: 'data' }) },
    { label: t('view.vault.templates.title'), onSelect: open({ kind: 'templates' }) },
    { group: t('view.vault.menu.tools') },
    { label: t('view.vault.generator.title'), onSelect: open({ kind: 'generator' }) },
    { separator: true },
    { label: t('view.vault.nuke.title'), onSelect: open({ kind: 'nuke' }), danger: true },
  ]

  return (
    <div>
      <div style={{ display: 'flex', gap: 8, alignItems: 'center', marginBottom: 12 }}>
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('view.vault.search')}
          aria-label={t('view.vault.search')}
          onKeyDown={(e) => e.key === 'Escape' && setQuery('')}
          style={{ flex: 1, minWidth: 0, padding: '9px 12px', background: 'var(--bg)', border: 'var(--hair) solid var(--border-strong)', borderRadius: 'var(--radius-sm)', color: 'var(--ink)', fontSize: 14 }}
        />
        <Menu label={`${whereLabel} ▾`} ariaLabel={`${t('view.vault.folder.label')}: ${whereLabel}`} items={folderItems} />
        <Menu primary label={t('view.vault.new.button')} items={newItems} />
        <Menu label="⋯" ariaLabel={t('view.vault.more')} items={moreItems} />
        <button className="btn btn-ghost btn-mini" onClick={doLock}>{t('view.vault.lock')}</button>
      </div>

      {!recoverySet && (
        <div className="form-warning" style={{ display: 'flex', alignItems: 'center', gap: 12, marginBottom: 12, flexWrap: 'wrap' }}>
          <span style={{ flex: 1, minWidth: 240 }}>{t('view.vault.recovery.banner')}</span>
          <button className="btn btn-primary btn-mini" onClick={() => setDialog({ kind: 'recovery', replacing: false })}>{t('view.vault.recovery.create')}</button>
        </div>
      )}
      {error && <div className="form-warning" style={{ marginBottom: 12 }}>{error}</div>}

      <div role="group" aria-label={t('view.vault.kinds')} className="vault-kinds">
        {filter.kind !== 'trash' && (
          <>
            <button aria-pressed={activeTab === null} className={tabClass(activeTab === null)} onClick={() => setKindTab(null)}>{t('view.vault.kind.all')}</button>
            {KINDS.filter((k) => counts[k]).map((k) => (
              <button key={k} aria-pressed={activeTab === k} className={tabClass(activeTab === k)} onClick={() => setKindTab(k)}>
                {t(KIND_LABEL[k])} {counts[k]}
              </button>
            ))}
            <div className="vault-layout">
              {layout.view === 'tiles' && (
                <input type="range" min={TILE.min} max={TILE.max} step={TILE.step} value={layout.tile} onChange={(e) => changeLayout({ tile: Number(e.target.value) })} aria-label={t('view.vault.view.size')} title={t('view.vault.view.size')} />
              )}
              <div className="diskmap-viewtabs" role="radiogroup" aria-label={t('view.vault.view.label')}>
                {VIEWS.map(([v, label]) => (
                  <button key={v} role="radio" aria-checked={layout.view === v} className={tabClass(layout.view === v)} onClick={() => changeLayout({ view: v })}>{t(label)}</button>
                ))}
              </div>
            </div>
          </>
        )}
      </div>

      {folderDraft && (
        <div style={{ display: 'flex', gap: 6, marginTop: 12 }}>
          <input
            type="text"
            value={folderDraft.name}
            onChange={(e) => setFolderDraft({ ...folderDraft, name: e.target.value })}
            onKeyDown={(e) => (e.key === 'Enter' ? saveFolder() : e.key === 'Escape' && setFolderDraft(null))}
            placeholder={t('view.vault.folder-name')}
            aria-label={t('view.vault.folder-name')}
            autoFocus
            style={{ padding: '6px 10px', background: 'var(--bg)', border: 'var(--hair) solid var(--border-strong)', color: 'var(--ink)', fontSize: 13 }}
          />
          <button className="btn btn-ghost btn-mini" onClick={saveFolder}>{t('view.vault.save')}</button>
          <button className="btn btn-ghost btn-mini" onClick={() => setFolderDraft(null)}>{t('common.cancel')}</button>
        </div>
      )}

      {filter.kind === 'trash' && !query ? (
        <>
          <div className="section-head">
            <h2>{t('view.vault.trash.title')}</h2>
            {trash.length > 0 && <button className="btn btn-ghost btn-mini" style={{ color: 'var(--critical)' }} onClick={emptyTrash}>{t('view.vault.trash.empty-button')}</button>}
          </div>
          <p style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 10 }}>{t('view.vault.trash.note')}</p>
          {trash.length === 0 ? (
            <div className="glass empty-state">{t('view.vault.trash.empty')}</div>
          ) : (
            <div className="clean-list">
              {trash.map((e) => (
                <div key={e.id} className="glass clean-row" style={{ opacity: 1 }}>
                  <button className="cr-path" style={plainButton} onClick={() => setDialog({ kind: 'detail', id: e.id })}>{e.title}</button>
                  <span className="cr-files">{formatDate(e.deleted_at)}</span>
                  <button className="btn btn-ghost btn-mini" onClick={() => attempt(() => vaultCall<boolean>({ cmd: 'restore_entry', id: e.id }))}>{t('view.vault.trash.restore')}</button>
                </div>
              ))}
            </div>
          )}
        </>
      ) : (
        <>
          {query && <p style={{ fontSize: 13, color: 'var(--muted)', marginTop: 12 }}>{t('view.vault.search-results', { n: shown.length })}</p>}
          {shown.length === 0 ? (
            <div className="glass empty-state" style={{ marginTop: 18 }}>{query ? t('view.vault.search-none') : filter.kind === 'favorites' ? t('view.vault.filter.favorites-empty') : t('view.vault.empty')}</div>
          ) : (
            <div className={split ? 'vault-split' : undefined}>
              <Wallet
                layout={layout}
                selected={beside?.id ?? null}
                entries={shown}
                only={activeTab}
                folderOf={mixed ? (e) => (e.folder_id === ROOT_FOLDER ? null : folderLabel(e.folder_id)) : null}
                onOpen={(id) => (split && !shown.find((e) => e.id === id)?.damaged ? setSelected(id) : setDialog({ kind: 'detail', id }))}
                onFavorite={(e) => attempt(() => vaultCall<boolean>({ cmd: 'set_favorite', id: e.id, favorite: !e.favorite }))}
                onCopyPassword={copyPassword}
                onCopyPublic={copyPublic}
                onTrash={(id) => attempt(() => vaultCall<boolean>({ cmd: 'delete_entry', id }))}
              />
              {split &&
                (beside ? (
                  // The key: another entry, or this one edited, starts over with its secrets hidden.
                  <SidePane key={`${beside.id}-${beside.updated}`}>
                    <EntryDetailModal inline id={beside.id} folderLabel={folderLabel} onClose={() => setSelected(null)} onEdit={(entry) => setDialog({ kind: 'edit', entry })} onChanged={load} />
                  </SidePane>
                ) : (
                  <SidePane empty>{t('view.vault.view.split-empty')}</SidePane>
                ))}
            </div>
          )}
        </>
      )}

      {dialog?.kind === 'detail' && (
        <EntryDetailModal id={dialog.id} folderLabel={folderLabel} onClose={() => setDialog(null)} onEdit={(entry) => setDialog({ kind: 'edit', entry })} onChanged={load} />
      )}
      {dialog?.kind === 'edit' && (
        <EntryForm templates={templates} folders={folders} folderId={currentFolder} existing={dialog.entry} note={dialog.note} template={dialog.template} onSaved={load} onClose={() => setDialog(null)} />
      )}
      {dialog?.kind === 'generator' && <PasswordGenerator onClose={() => setDialog(null)} />}
      {dialog?.kind === 'quick' && <QuickSettingsModal onClose={() => setDialog(null)} />}
      {dialog?.kind === 'browser' && <BrowserSettingsModal onClose={() => setDialog(null)} />}
      {dialog?.kind === 'ssh' && (
        <SshKeyModal
          folderId={currentFolder}
          onClose={() => setDialog(null)}
          onCreated={(id) => {
            load()
            setDialog({ kind: 'detail', id })
          }}
        />
      )}
      {dialog?.kind === 'log' && <AccessLogModal onClose={() => setDialog(null)} />}
      {dialog?.kind === 'alarm' && <AlarmModal onClose={() => setDialog(null)} />}
      {dialog?.kind === 'audit' && <SecurityAuditModal onClose={() => setDialog(null)} onOpenEntry={(id) => setDialog({ kind: 'detail', id })} />}
      {dialog?.kind === 'templates' && <TemplatesModal templates={templates} onClose={() => setDialog(null)} onChanged={load} />}
      {dialog?.kind === 'data' && (
        <DataModal
          folders={folders}
          rootId={ROOT_FOLDER}
          onClose={() => setDialog(null)}
          onRecovery={(replacing) => setDialog({ kind: 'recovery', replacing })}
          onImported={(id) => {
            load()
            setQuery('')
            setFilter({ kind: 'folder', id })
          }}
        />
      )}
      {dialog?.kind === 'pin' && <ChangePinModal onClose={() => setDialog(null)} />}
      {dialog?.kind === 'nuke' && <NukeModal onClose={() => setDialog(null)} onGone={onLocked} />}
      {dialog?.kind === 'two-factor' && <TwoFactorModal onClose={() => setDialog(null)} />}
      {dialog?.kind === 'recovery' && (
        <RecoveryCodeModal
          replacing={dialog.replacing}
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null)
            onRecoveryChanged()
          }}
        />
      )}
    </div>
  )
}

// ---------------------------------------------------------------- destroy the vault

/** The PIN twice, then the vault, its key and the copies the updates kept are gone for good. */
function NukeModal({ onClose, onGone }: { onClose: () => void; onGone: () => void }) {
  const [pin, setPin] = useState('')
  const [again, setAgain] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  async function submit() {
    setError(null)
    if (!pinOk(pin)) return setError(t('view.vault.pin-length'))
    if (pin !== again) return setError(t('view.vault.nuke.mismatch'))
    if (!(await confirmAction(t('view.vault.nuke.confirm')))) return
    setBusy(true)
    try {
      await vaultCall<number>({ cmd: 'nuke', pin, pin_again: again })
      onGone()
    } catch (e) {
      setError(message(e))
      setBusy(false)
    }
  }

  return (
    <Modal onClose={onClose} style={{ maxWidth: 400 }}>
      <ModalHead title={t('view.vault.nuke.title')} onClose={onClose} />
      <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
        <div className="form-warning">{t('view.vault.nuke.warning')}</div>
        <PinInput label={t('view.vault.nuke.pin')} value={pin} onChange={setPin} onEnter={submit} autoFocus />
        <PinInput label={t('view.vault.nuke.pin-again')} value={again} onChange={setAgain} onEnter={submit} />
        {error && <div className="form-warning">{error}</div>}
        <button className="btn btn-primary btn-danger" style={{ width: '100%', justifyContent: 'center' }} onClick={submit} disabled={busy}>
          {busy ? t('view.vault.wait') : t('view.vault.nuke.submit')}
        </button>
      </div>
    </Modal>
  )
}

// ---------------------------------------------------------------- change PIN

function ChangePinModal({ onClose }: { onClose: () => void }) {
  const [oldPin, setOldPin] = useState('')
  const [newPin, setNewPin] = useState('')
  const [confirmPin, setConfirmPin] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [done, setDone] = useState(false)

  async function submit() {
    setError(null)
    if (!pinOk(newPin) || !pinOk(oldPin)) return setError(t('view.vault.pin-length'))
    if (newPin !== confirmPin) return setError(t('view.vault.change-pin.mismatch'))
    setBusy(true)
    try {
      await vaultCall<boolean>({ cmd: 'change_pin', old_pin: oldPin, new_pin: newPin })
      setDone(true)
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Modal onClose={onClose} style={{ maxWidth: 380 }}>
      <ModalHead title={t('view.vault.change-pin.title')} onClose={onClose} />
      {done ? (
        <div className="glass empty-state" style={{ padding: 20 }}>{t('view.vault.change-pin.done')}</div>
      ) : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <PinInput label={t('view.vault.change-pin.current')} value={oldPin} onChange={setOldPin} onEnter={submit} autoFocus />
          <PinInput label={t('view.vault.change-pin.new')} value={newPin} onChange={setNewPin} onEnter={submit} />
          <PinInput label={t('view.vault.change-pin.repeat')} value={confirmPin} onChange={setConfirmPin} onEnter={submit} />
          {error && <div className="form-warning">{error}</div>}
          <button className="btn btn-primary" style={{ width: '100%', justifyContent: 'center' }} onClick={submit} disabled={busy}>
            {busy ? t('view.vault.saving') : t('view.vault.change-pin.title')}
          </button>
        </div>
      )}
    </Modal>
  )
}
