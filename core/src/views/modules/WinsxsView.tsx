import { useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { confirmAction, withRestorePoint } from '../../components/confirm'
import type { ApiResponse } from '../../data/callModule'
import { formatBytes } from './TempCleanView'
import { t, type Key } from '../../i18n'

interface ExecResult {
  success: boolean
  output: string
  error: string | null
}

/** DISM's numbers, read by the core; a size it could not read is null. */
interface StoreReport {
  explorer_bytes: number | null
  actual_bytes: number | null
  shared_bytes: number | null
  backups_bytes: number | null
  cache_bytes: number | null
  last_cleanup: string
  reclaimable_packages: number
  recommended: string
}

interface Analysis extends ExecResult {
  report?: StoreReport
}

const failed = (e: unknown): ExecResult => ({ success: false, output: '', error: String(e) })

/** The parts of the store, in the order the bar draws them. */
const PARTS = [
  { key: 'shared_bytes', label: 'view.winsxs.part.shared' },
  { key: 'backups_bytes', label: 'view.winsxs.part.backups' },
  { key: 'cache_bytes', label: 'view.winsxs.part.cache' },
] as const satisfies readonly { key: keyof StoreReport; label: Key }[]

const size = (bytes: number | null) => (bytes == null ? '—' : formatBytes(bytes))

async function analyze(): Promise<Analysis> {
  await invoke('request_permission', { capability: 'fs-system' })
  const res = await invoke<ApiResponse<Analysis>>('analyze_component_store')
  return res.ok ? res.data : failed(res.error)
}

/** What the store holds, as tiles and one bar split into its parts. */
function StoreChart({ report, freed }: { report: StoreReport; freed: number | null }) {
  const parts = PARTS.map((p) => ({ ...p, bytes: report[p.key] }))
  const total = parts.every((p) => p.bytes != null) ? parts.reduce((sum, p) => sum + (p.bytes ?? 0), 0) : 0
  const reclaimable = report.backups_bytes != null && report.cache_bytes != null ? report.backups_bytes + report.cache_bytes : null

  return (
    <>
      <div className="clean-summary glass sxs-summary">
        <div>
          <div className="cs-label">{t('view.winsxs.actual')}</div>
          <div className="cs-value mono">{size(report.actual_bytes)}</div>
          {report.explorer_bytes != null && (
            <div className="xc-summary-label">{t('view.winsxs.explorer', { size: formatBytes(report.explorer_bytes) })}</div>
          )}
        </div>
        <div>
          <div className="cs-label">{t('view.winsxs.reclaimable')}</div>
          <div className="cs-value mono" style={{ color: 'var(--accent)' }}>{size(reclaimable)}</div>
        </div>
        <div>
          <div className="cs-label">{t('view.winsxs.packages')}</div>
          <div className="cs-value mono">{report.reclaimable_packages}</div>
        </div>
        <div>
          <div className="cs-label">{t('view.winsxs.recommended')}</div>
          <div className="cs-value">{report.recommended}</div>
        </div>
        <div>
          <div className="cs-label">{t('view.winsxs.last-cleanup')}</div>
          <div className="cs-value mono sxs-date">{report.last_cleanup}</div>
        </div>
        {freed != null && (
          <div>
            <div className="cs-label">{t('view.winsxs.freed')}</div>
            <div className="cs-value mono" style={{ color: 'var(--good)' }}>{formatBytes(freed)}</div>
          </div>
        )}
      </div>

      {total > 0 && (
        <div className="glass xc-result">
          <div className="disk-row__track sxs-bar" role="img" aria-label={parts.map((p) => `${t(p.label)}: ${size(p.bytes)}`).join(', ')}>
            {parts.map((p) => (
              <span key={p.key} className="sxs-seg" data-part={p.key} style={{ width: `${((p.bytes ?? 0) / total) * 100}%` }} />
            ))}
          </div>
          <div className="sxs-legend">
            {parts.map((p) => (
              <span key={p.key}>
                <i className="sxs-seg" data-part={p.key} />
                {t(p.label)} <span className="mono">{size(p.bytes)}</span>
              </span>
            ))}
          </div>
        </div>
      )}
    </>
  )
}

/**
 * The component store (WinSxS) through DISM. Both the check and the cleanup
 * need an administrator. The core reads DISM's report into numbers; its own
 * wording — in the system's language — stays one click away. The cleanup
 * makes a restore point first and checks the store again afterwards.
 */
export function WinsxsView() {
  const [busy, setBusy] = useState<'analyze' | 'clean' | null>(null)
  const [analysis, setAnalysis] = useState<Analysis | null>(null)
  const [cleaned, setCleaned] = useState<ExecResult | null>(null)
  const [freed, setFreed] = useState<number | null>(null)

  async function check() {
    setBusy('analyze')
    setCleaned(null)
    setFreed(null)
    try {
      setAnalysis(await analyze())
    } catch (e) {
      setAnalysis(failed(e))
    } finally {
      setBusy(null)
    }
  }

  async function clean() {
    if (!(await confirmAction(t('view.winsxs.clean.confirm')))) return
    const before = analysis?.report?.actual_bytes ?? null
    setBusy('clean')
    setCleaned(null)
    setFreed(null)
    try {
      await invoke('request_permission', { capability: 'fs-system' })
      await invoke('request_permission', { capability: 'restore-point' })
      const res = await withRestorePoint((allowRecent) => invoke<ApiResponse<ExecResult>>('clean_component_store', { allowRecent }))
      if (!res) return
      const result = res.ok ? res.data : failed(res.error)
      setCleaned(result)
      // Even a failed cleanup may have removed part, so the chart is redrawn either way.
      setBusy('analyze')
      const after = await analyze()
      setAnalysis(after)
      const now = after.report?.actual_bytes
      if (result.success && before != null && now != null) setFreed(Math.max(0, before - now))
    } catch (e) {
      setCleaned(failed(e))
    } finally {
      setBusy(null)
    }
  }

  const errors = [analysis?.error, cleaned?.error].filter(Boolean)
  const raw = [analysis?.output, cleaned?.output].filter(Boolean).join('\n').trim()

  return (
    <>
      <div className="glass xc-summary">
        <div>
          <div className="xc-summary-value">{t('view.winsxs.title')}</div>
          <div className="xc-summary-label">{t('view.winsxs.desc')}</div>
        </div>
        <div style={{ display: 'flex', gap: 8 }}>
          <button className="btn btn-ghost" onClick={check} disabled={busy !== null}>
            {busy === 'analyze' ? t('view.winsxs.analyzing') : t('view.winsxs.analyze')}
          </button>
          <button className="btn btn-primary" onClick={clean} disabled={busy !== null}>
            {busy === 'clean' ? t('view.winsxs.cleaning') : t('view.winsxs.clean')}
          </button>
        </div>
      </div>

      {busy && (
        <div className="glass xc-result" role="status">
          <span className="scan-spinner" aria-hidden="true" />
          {busy === 'clean' ? t('view.winsxs.cleaning.note') : t('view.winsxs.analyzing.note')}
        </div>
      )}

      {errors.length > 0 && (
        <div className="glass xc-result">
          {errors.map((e, i) => <div key={i} className="xc-error">{e}</div>)}
        </div>
      )}

      {analysis?.report && <StoreChart report={analysis.report} freed={freed} />}

      {raw && (
        <details className="glass xc-result">
          <summary>{t('view.winsxs.raw')}</summary>
          <pre className="mono" style={{ whiteSpace: 'pre-wrap', margin: '8px 0 0' }}>{raw}</pre>
        </details>
      )}
    </>
  )
}
