import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Preparing } from '../../components/Preparing'
import { callModule } from '../../data/callModule'
import { t } from '../../i18n'

interface Upgrade {
  name: string
  id: string
  version: string
  available: string
  source: string
  /** winget shortened the id to fit its table, so it cannot be named back. */
  truncated: boolean
}

interface ScanData {
  upgrades: Upgrade[]
  error: string | null
}

/** One pass over the picked apps: how far it got and what did not update. */
interface Run {
  total: number
  done: number
  current: Upgrade | null
  failed: { name: string; error: string }[]
}

/**
 * Applications winget can update. Listing is the user's own winget;
 * updating runs elevated, so machine-wide installers do not ask again.
 * Apps update one at a time, and each leaves the list once it has.
 */
export function WingetView() {
  const [scan, setScan] = useState<ScanData | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [picked, setPicked] = useState<Set<string>>(new Set())
  const [run, setRun] = useState<Run | null>(null)
  // Set on the click itself: the permission prompt and the closing rescan both come before or after any app is running.
  const [busy, setBusy] = useState(false)

  async function load() {
    setError(null)
    try {
      const res = await callModule<ScanData>('winget-ui', { cmd: 'scan' })
      if (!res.ok) return setError(res.error)
      setScan(res.data)
      setPicked(new Set(res.data.upgrades.filter((u) => !u.truncated).map((u) => u.id)))
    } catch (e) {
      setError(String(e))
    }
  }

  useEffect(() => {
    load()
  }, [])

  function toggle(id: string) {
    setPicked((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  async function upgrade() {
    if (!scan) return
    const queue = scan.upgrades.filter((u) => picked.has(u.id))
    const failed: Run['failed'] = []
    const total = queue.length
    setBusy(true)
    try {
      await invoke('request_permission', { capability: 'pkg' })
    } catch (e) {
      setRun({ total, done: 0, current: null, failed: [{ name: t('view.winget.permission'), error: String(e) }] })
      setBusy(false)
      return
    }
    try {
      for (const [done, app] of queue.entries()) {
        setRun({ total, done, current: app, failed: [...failed] })
        try {
          await invoke('winget_upgrade', { id: app.id })
          setScan((prev) => prev && { ...prev, upgrades: prev.upgrades.filter((u) => u.id !== app.id) })
        } catch (e) {
          failed.push({ name: app.name, error: String(e) })
        }
      }
      setRun({ total, done: total, current: null, failed })
      // What winget now says, rather than what this pass assumed.
      await load()
    } finally {
      setBusy(false)
    }
  }

  if (error && !scan) {
    return (
      <div className="glass empty-state" style={{ color: 'var(--critical)' }}>
        {t('view.winget.error', { error })}
        <br />
        <button className="btn btn-ghost" onClick={load}>{t('view.winget.retry')}</button>
      </div>
    )
  }
  if (!scan) {
    return <Preparing title={t('view.winget.loading.title')} note={t('view.winget.loading.note')} />
  }

  const pct = run && run.total > 0 ? Math.round((run.done / run.total) * 100) : 0

  return (
    <>
      <div className="glass xc-summary">
        <div>
          <div className="xc-summary-value mono">{scan.upgrades.length}</div>
          <div className="xc-summary-label">{t('view.winget.count-label')}</div>
        </div>
        <button className="btn btn-primary" onClick={upgrade} disabled={busy || picked.size === 0}>
          {busy ? t('view.winget.upgrading') : t('view.winget.upgrade-selected', { n: picked.size })}
        </button>
      </div>

      {run && (
        <div className="glass wg-status" role="status" aria-live="polite">
          <div className="wg-status__now">
            <span>
              {run.current
                ? t('view.winget.now', { name: run.current.name })
                : t('view.winget.finished', { n: run.done - run.failed.length })}
            </span>
            <span className="mono">{t('view.winget.progress', { done: run.done, total: run.total })}</span>
          </div>
          <div
            className="disk-row__track"
            role="progressbar"
            aria-label={t('view.winget.progress-label')}
            aria-valuemin={0}
            aria-valuemax={run.total}
            aria-valuenow={run.done}
          >
            <div className="disk-row__fill" style={{ width: `${pct}%` }} />
          </div>
          {run.current && <span className="scan-spinner" aria-hidden="true" />}
          {run.failed.map((f, i) => (
            <div key={i} className="xc-error">{f.name}: {f.error}</div>
          ))}
        </div>
      )}

      {scan.error && (
        <div className="glass xc-result">
          <div className="xc-error">{scan.error}</div>
        </div>
      )}

      {scan.upgrades.length === 0 ? (
        <div className="glass empty-state">{t('view.winget.up-to-date')}</div>
      ) : (
        <div className="clean-list">
          {scan.upgrades.map((u) => {
            const now = run?.current?.id === u.id
            return (
              <label
                key={u.id}
                className={`glass clean-row${picked.has(u.id) ? ' checked' : ''}${now ? ' is-running' : ''}`}
                title={u.truncated ? t('view.winget.truncated') : u.id}
              >
                <input type="checkbox" checked={picked.has(u.id)} disabled={u.truncated || busy} onChange={() => toggle(u.id)} />
                <span className="cr-path">{u.name}</span>
                {now && <span className="chip medium">{t('view.winget.running')}</span>}
                <span className="mono">
                  {u.version} → {u.available}
                </span>
              </label>
            )
          })}
        </div>
      )}
    </>
  )
}
