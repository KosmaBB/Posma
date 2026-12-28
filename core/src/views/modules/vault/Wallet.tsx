import type { Key } from '../../../i18n'
import { t } from '../../../i18n'
import { copySecret, hostOf } from './common'
import type { EntryKind, EntrySummary } from './types'

/** The order the wallet shows its sections in. */
export const KINDS: EntryKind[] = ['card', 'login', 'identity', 'note', 'ssh', 'other']

export const KIND_LABEL: Record<EntryKind, Key> = {
  card: 'view.vault.kind.card',
  login: 'view.vault.kind.login',
  identity: 'view.vault.kind.identity',
  note: 'view.vault.kind.note',
  ssh: 'view.vault.kind.ssh',
  other: 'view.vault.kind.other',
}

/** Tiles, a dense list, or a list with the chosen entry open beside it. */
export type WalletView = 'tiles' | 'list' | 'split'
export const VIEWS: [WalletView, Key][] = [
  ['tiles', 'view.vault.view.tiles'],
  ['list', 'view.vault.view.list'],
  ['split', 'view.vault.view.split'],
]
export const TILE = { min: 160, max: 360, step: 20, normal: 220 }
const LAYOUT_KEY = 'posma.vault.layout'

export interface WalletLayout {
  view: WalletView
  /** The least width of one tile, in px. */
  tile: number
}

export function loadLayout(): WalletLayout {
  try {
    const { view, tile } = JSON.parse(localStorage.getItem(LAYOUT_KEY) ?? '{}') as Partial<WalletLayout>
    return {
      view: VIEWS.find(([v]) => v === view)?.[0] ?? 'tiles',
      tile: typeof tile === 'number' ? Math.min(TILE.max, Math.max(TILE.min, tile)) : TILE.normal,
    }
  } catch {
    return { view: 'tiles', tile: TILE.normal }
  }
}

export function saveLayout(layout: WalletLayout) {
  localStorage.setItem(LAYOUT_KEY, JSON.stringify(layout))
}

export interface WalletActions {
  onOpen: (id: number) => void
  onFavorite: (entry: EntrySummary) => void
  onCopyPassword: (id: number) => void
  onCopyPublic: (id: number) => void
  onTrash: (id: number) => void
}

interface Props extends WalletActions {
  layout: WalletLayout
  /** The entry open beside the list (split view). */
  selected: number | null
  entries: EntrySummary[]
  /** One kind's section, or every non-empty one. */
  only: EntryKind | null
  /** Each entry's folder, when the list mixes folders. */
  folderOf: ((entry: EntrySummary) => string | null) | null
}

/** Entries in sections by kind: as tiles, with payment cards drawn as cards, or as rows. */
export function Wallet({ entries, only, folderOf, layout, selected, ...actions }: Props) {
  const kinds = only ? [only] : KINDS.filter((k) => entries.some((e) => e.kind === k))
  return (
    <div style={{ '--tile': `${layout.tile}px` } as React.CSSProperties}>
      {kinds.map((kind) => {
        const shown = entries.filter((e) => e.kind === kind)
        return (
          <section key={kind}>
            <div className="section-head">
              <h2>{t(KIND_LABEL[kind])}</h2>
              <span style={{ fontSize: 12, color: 'var(--muted)' }}>{kind === 'card' && layout.view === 'tiles' ? t('view.vault.card.hint') : shown.length}</span>
            </div>
            {layout.view === 'tiles' ? (
              <div className={kind === 'card' ? 'wallet-cards' : 'wallet-grid'}>
                {shown.map((e) => (kind === 'card' && !e.damaged ? <PayCard key={e.id} entry={e} onOpen={actions.onOpen} /> : <Tile key={e.id} entry={e} folder={folderOf?.(e) ?? null} {...actions} />))}
              </div>
            ) : (
              <div className="clean-list wallet-list">
                {shown.map((e) => <Tile key={e.id} entry={e} folder={folderOf?.(e) ?? null} row={layout.view === 'split' ? 'slim' : 'full'} current={e.id === selected} {...actions} />)}
              </div>
            )}
          </section>
        )
      })}
    </div>
  )
}

function PayCard({ entry, onOpen }: { entry: EntrySummary; onOpen: (id: number) => void }) {
  const face = entry.card
  return (
    <button className="pay-card" data-brand={face?.brand ?? undefined} onClick={() => onOpen(entry.id)} aria-label={[entry.title, face?.brand, face?.last4 && `•••• ${face.last4}`].filter(Boolean).join(', ')}>
      <div className="pay-card__row">
        <span>{entry.title}</span>
        <span style={{ opacity: 0.8 }}>{face?.brand ?? ''}</span>
      </div>
      <div className="pay-card__number">•••• •••• •••• {face?.last4 ?? '••••'}</div>
      <div className="pay-card__foot">
        <span>{face?.holder ?? ''}</span>
        <span>{entry.favorite ? '★' : ''}</span>
      </div>
    </button>
  )
}

function subline(entry: EntrySummary, folder: string | null): string {
  const what = entry.kind === 'note' ? t('view.vault.note.hidden') : entry.kind === 'ssh' ? t('view.vault.kind.ssh-one') : entry.kind === 'card' ? [entry.card?.brand, entry.card?.last4 && `•••• ${entry.card.last4}`].filter(Boolean).join(' ') : [entry.username, hostOf(entry.url)].filter(Boolean).join(' · ')
  return [what, folder].filter(Boolean).join(' · ')
}

interface TileProps extends WalletActions {
  entry: EntrySummary
  folder: string | null
  /** One line of a list: 'full' with its buttons, 'slim' where the entry opens beside the list. */
  row?: 'full' | 'slim'
  current?: boolean
}

function Tile({ entry, folder, row, current, onOpen, onFavorite, onCopyPassword, onCopyPublic, onTrash }: TileProps) {
  const stop = (action: () => void) => (ev: React.MouseEvent) => {
    ev.stopPropagation()
    action()
  }
  return (
    <div className={`glass wallet-tile ${row ? `wallet-row wallet-row--${row}` : ''} ${current ? 'is-current' : ''}`} onClick={() => onOpen(entry.id)}>
      <div className="wallet-tile__title">
        <button style={{ background: 'none', border: 0, padding: 0, font: 'inherit', color: 'inherit', cursor: 'pointer', textAlign: 'left', minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} aria-current={current || undefined} onClick={stop(() => onOpen(entry.id))}>
          {entry.title}
        </button>
        <button
          style={{ background: 'none', border: 0, padding: '0 2px', color: 'var(--muted)', cursor: 'pointer', font: 'inherit' }}
          onClick={stop(() => onFavorite(entry))}
          aria-pressed={entry.favorite}
          aria-label={entry.favorite ? t('view.vault.detail.favorite-on') : t('view.vault.detail.favorite-off')}
        >
          {entry.favorite ? '★' : '☆'}
        </button>
      </div>
      {entry.damaged ? (
        <div className="wallet-tile__sub" style={{ color: 'var(--critical)' }} title={t('view.vault.damaged.why')}>{t('view.vault.damaged.chip')}</div>
      ) : (
        <div className="wallet-tile__sub">{subline(entry, folder)}</div>
      )}
      {row !== 'slim' && <div className="wallet-tile__actions">
        {entry.damaged ? (
          <button className="btn btn-ghost btn-mini" style={{ color: 'var(--critical)' }} onClick={stop(() => onTrash(entry.id))}>{t('view.vault.detail.delete')}</button>
        ) : (
          <>
            {entry.username && entry.kind === 'login' && <button className="btn btn-ghost btn-mini" onClick={stop(() => copySecret(entry.username ?? ''))}>{t('view.vault.copy-login')}</button>}
            {entry.has_password && <button className="btn btn-ghost btn-mini" onClick={stop(() => onCopyPassword(entry.id))}>{t('view.vault.copy-password')}</button>}
            {entry.ssh && <button className="btn btn-ghost btn-mini" onClick={stop(() => onCopyPublic(entry.id))}>{t('view.vault.ssh.copy-public')}</button>}
            {entry.tags.slice(0, 2).map((tag) => <span key={tag} className="chip os">#{tag}</span>)}
          </>
        )}
      </div>}
    </div>
  )
}
