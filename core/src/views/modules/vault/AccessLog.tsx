import { useEffect, useState } from 'react'
import { Modal } from '../../../components/Modal'
import { locale, t, type Key } from '../../../i18n'
import { vaultCall } from '../vaultApi'
import { message, ModalHead } from './common'
import type { Alarm, LogItem } from './types'

const ACTION: Record<LogItem['action'], Key> = {
  show: 'view.vault.log.action.show',
  copy: 'view.vault.log.action.copy',
  edit: 'view.vault.log.action.edit',
  history: 'view.vault.log.action.history',
  fill: 'view.vault.log.action.fill',
  file: 'view.vault.log.action.file',
  unlock: 'view.vault.log.action.unlock',
  wrong_pin: 'view.vault.log.action.wrong_pin',
  wrong_code: 'view.vault.log.action.wrong_code',
  export: 'view.vault.log.action.export',
  backup: 'view.vault.log.action.backup',
  alarm: 'view.vault.log.action.alarm',
  sign: 'view.vault.log.action.sign',
}

const SOURCE: Record<LogItem['source'], Key> = {
  app: 'view.vault.log.source.app',
  quick: 'view.vault.log.source.quick',
  extension: 'view.vault.log.source.extension',
  agent: 'view.vault.log.source.agent',
}

/** A newer vault may log what this version has no words for: it shows as sent. */
const label = (keys: Record<string, Key>, value: string): string => (keys[value] ? t(keys[value]) : value)

/** The log needs the time to the second, not just the day. */
function when(unix: number): string {
  return new Intl.DateTimeFormat(locale(), { dateStyle: 'short', timeStyle: 'medium' }).format(new Date(unix * 1000))
}

function Row({ item }: { item: LogItem }) {
  const what = [item.title, item.field].filter(Boolean).join(' · ')
  return (
    <div style={{ display: 'flex', gap: 10, fontSize: 13, alignItems: 'baseline', flexWrap: 'wrap' }}>
      <span className="mono" style={{ color: 'var(--muted)', minWidth: 150 }}>{when(item.at)}</span>
      <span style={{ flex: 1, minWidth: 160, color: ['alarm', 'wrong_pin', 'wrong_code'].includes(item.action) ? 'var(--critical)' : 'var(--ink)' }}>
        {label(ACTION, item.action)}
        {what && <span style={{ color: 'var(--muted)' }}> — {what}</span>}
      </span>
      <span style={{ color: 'var(--dim)', fontSize: 12 }}>{label(SOURCE, item.source)}</span>
    </div>
  )
}

const list = { display: 'flex', flexDirection: 'column', gap: 6 } as const

/** Who took what out of the vault, and when: newest first. */
export function AccessLogModal({ onClose }: { onClose: () => void }) {
  const [items, setItems] = useState<LogItem[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    vaultCall<LogItem[]>({ cmd: 'access_log', limit: 2000 }).then(setItems).catch((e) => setError(message(e)))
  }, [])
  return (
    <Modal onClose={onClose} style={{ maxWidth: 640, maxHeight: '90vh', overflowY: 'auto' }}>
      <ModalHead title={t('view.vault.log.title')} onClose={onClose} />
      <p style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 12 }}>{t('view.vault.log.note')}</p>
      {error && <div className="form-warning">{error}</div>}
      {items?.length === 0 && <div className="glass empty-state">{t('view.vault.log.empty')}</div>}
      <div style={list}>{items?.map((item, i) => <Row key={`${item.at}-${i}`} item={item} />)}</div>
    </Modal>
  )
}

/** After the theft guard locked the vault: what left it in that session. Stays until "Got it". */
export function AlarmModal({ onClose }: { onClose: () => void }) {
  const [alarm, setAlarm] = useState<Alarm | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    vaultCall<Alarm | null>({ cmd: 'alarm' }).then(setAlarm).catch((e) => setError(message(e)))
  }, [])
  async function ack() {
    try {
      await vaultCall<boolean>({ cmd: 'alarm_ack' })
      onClose()
    } catch (e) {
      setError(message(e))
    }
  }
  return (
    <Modal onClose={onClose} style={{ maxWidth: 600, maxHeight: '90vh', overflowY: 'auto' }}>
      <ModalHead title={t('view.vault.alarm.title')} onClose={onClose} />
      {error && <div className="form-warning">{error}</div>}
      {alarm && (
        <>
          <p style={{ fontSize: 13, color: 'var(--muted)', marginBottom: 12 }}>{t('view.vault.alarm.note', { date: when(alarm.at), source: label(SOURCE, alarm.source) })}</p>
          <div style={list}>{alarm.taken.map((item, i) => <Row key={`${item.at}-${i}`} item={item} />)}</div>
        </>
      )}
      <button className="btn btn-primary" style={{ marginTop: 16 }} onClick={ack}>{t('view.vault.alarm.ack')}</button>
    </Modal>
  )
}
