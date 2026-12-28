import { useCallback, useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Icon } from '../../../components/Icons'
import { Modal } from '../../../components/Modal'
import { formatNumber, t } from '../../../i18n'
import { vaultCall } from '../vaultApi'
import { message, ModalHead, STRENGTH_LABEL } from './common'
import type { AuditResult, Hit } from './types'

/** HIBP answers fast; a few lookups at once keep a big vault's check short. */
const PARALLEL = 4

function HitList({ title, hits, onOpen, extra }: { title: string; hits: Hit[]; onOpen: (id: number) => void; extra?: (h: Hit) => React.ReactNode }) {
  if (hits.length === 0) return null
  return (
    <div style={{ marginBottom: 14 }}>
      <div className="section-head" style={{ marginTop: 10 }}><h2 style={{ fontSize: 13 }}>{title}</h2><span className="count">{hits.length}</span></div>
      <div className="clean-list">
        {hits.map((h, i) => (
          <button key={`${h.entry_id}-${h.field}-${i}`} className="glass clean-row" style={{ cursor: 'pointer', opacity: 1, width: '100%', textAlign: 'left', font: 'inherit', color: 'inherit' }} onClick={() => onOpen(h.entry_id)}>
            <span className="cr-path">{h.entry_title}<span style={{ color: 'var(--muted)', marginLeft: 8, fontSize: 13 }}>{h.field}</span></span>
            {extra?.(h)}
          </button>
        ))}
      </div>
    </div>
  )
}

export function SecurityAuditModal({ onClose, onOpenEntry }: { onClose: () => void; onOpenEntry: (id: number) => void }) {
  const [result, setResult] = useState<AuditResult | null>(null)
  const [progress, setProgress] = useState<{ done: number; total: number } | null>(null)
  const [error, setError] = useState<string | null>(null)

  const load = useCallback(() => vaultCall<AuditResult>({ cmd: 'security_audit' }).then(setResult).catch((e) => setError(message(e))), [])
  useEffect(() => {
    load()
  }, [load])

  async function checkBreaches() {
    setError(null)
    try {
      const prefixes = await vaultCall<string[]>({ cmd: 'breach_prefixes' })
      setProgress({ done: 0, total: prefixes.length })
      let next = 0
      let done = 0
      async function worker() {
        while (next < prefixes.length) {
          const prefix = prefixes[next++]
          const body = await invoke<string>('hibp_range', { prefix })
          await vaultCall<number>({ cmd: 'breach_match', prefix, body })
          setProgress({ done: ++done, total: prefixes.length })
        }
      }
      await Promise.all(Array.from({ length: Math.min(PARALLEL, prefixes.length) }, worker))
      await load()
    } catch (e) {
      setError(message(e))
    } finally {
      setProgress(null)
    }
  }

  const open = (id: number) => {
    onClose()
    onOpenEntry(id)
  }
  const clean = result && result.weak.length + result.reused.length + result.common.length + result.old.length + result.breached.length === 0

  return (
    <Modal onClose={onClose} style={{ maxWidth: 600, maxHeight: '90vh', overflowY: 'auto' }}>
      <ModalHead title={t('view.vault.audit.title')} onClose={onClose} />
      {error && <div className="form-warning" style={{ marginBottom: 12 }}>{error}</div>}
      {!result && !error && <div className="glass empty-state">{t('view.vault.audit.analyzing')}</div>}
      {result && (
        <>
          <div style={{ display: 'flex', alignItems: 'baseline', gap: 14, marginBottom: 6 }}>
            <span className="mono" style={{ fontSize: 44, lineHeight: 1, color: result.score >= 80 ? 'var(--ink)' : result.score >= 50 ? 'var(--warn)' : 'var(--critical)' }}>{result.score}</span>
            <span style={{ color: 'var(--muted)', fontSize: 13 }}>{t('view.vault.audit.score', { n: result.checked })}</span>
          </div>

          <div className="form-preview" style={{ margin: '12px 0', display: 'flex', flexDirection: 'column', gap: 8 }}>
            <span style={{ fontSize: 13 }}>{result.breaches_checked ? t('view.vault.audit.breach-done') : t('view.vault.audit.breach-why')}</span>
            {progress ? (
              <span className="mono" style={{ fontSize: 12 }}>{t('view.vault.audit.breach-progress', { done: progress.done, total: progress.total })}</span>
            ) : (
              <button className="btn btn-ghost btn-mini" style={{ alignSelf: 'flex-start' }} onClick={checkBreaches} disabled={result.checked === 0}>
                {result.breaches_checked ? t('view.vault.audit.breach-again') : t('view.vault.audit.breach-run')}
              </button>
            )}
          </div>

          {clean ? (
            <div className="glass empty-state" style={{ padding: 24 }}>
              <div className="done-badge"><Icon name="check" /></div>
              {t('view.vault.audit.none')}
            </div>
          ) : (
            <>
              <HitList
                title={t('view.vault.audit.breached')}
                hits={result.breached}
                onOpen={open}
                extra={(h) => <span className="chip critical">{t('view.vault.audit.breach-count', { n: formatNumber(h.count ?? 0) })}</span>}
              />
              <HitList title={t('view.vault.audit.weak-title')} hits={result.weak} onOpen={open} extra={(h) => h.score !== undefined && <span className={`chip ${STRENGTH_LABEL[h.score].chip}`}>{STRENGTH_LABEL[h.score].label}</span>} />
              <HitList title={t('view.vault.audit.common')} hits={result.common} onOpen={open} />
              <HitList title={t('view.vault.audit.reused-title')} hits={result.reused.flatMap((g) => g.entries)} onOpen={open} />
              <HitList title={t('view.vault.audit.old')} hits={result.old} onOpen={open} extra={(h) => <span className="chip medium">{t('view.vault.audit.days', { n: h.days ?? 0 })}</span>} />
            </>
          )}
        </>
      )}
    </Modal>
  )
}
