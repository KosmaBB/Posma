/**
 * Updates as the user set them (Settings → Aktualizacje). Once, it asks how
 * to check. At the first start of a new core it installs the modules that
 * core needs. With checking on, it shows one window of what is newer: the
 * core for everyone, modules only where installed
 * (core/src-tauri/src/update.rs). On the shared Modal, so every world has it.
 */
import { useCallback, useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { getVersion } from '@tauri-apps/api/app'
import { Modal } from './Modal'
import { confirmAction } from './confirm'
import { openReleases } from './UpdateReminder'
import { installError, installModule } from '../data/moduleFiles'
import { moduleById } from '../data/modules'
import type { AppState } from '../state/appState'
import type { SettingsState, UpdateMode } from '../state/settings'
import { t, type Key } from '../i18n'

/** Settings, and a module that needs a newer core, send this to check right away, whatever the mode. */
export const CHECK_UPDATES_EVENT = 'posma:check-updates'
/** The core version of the last start, to spot the first start after an update. */
const LAST_VERSION_KEY = 'posma.core-version'
/** Modules the update window left waiting for the new core. */
const WAITING_KEY = 'posma.modules-waiting'

type Importance = 'comfort' | 'performance' | 'important' | 'critical'
interface Text {
  pl: string
  en: string
}
interface Note {
  version: string
  notes: Text
  reason: Text | null
}
interface UpdateItem {
  id: string
  current: string
  new: string
  importance: Importance
  notes: Note[]
  waitsForCore: boolean
}

const IMPORTANCE: Record<Importance, { label: Key; chip: string }> = {
  comfort: { label: 'updates.importance.comfort', chip: 'low' },
  performance: { label: 'updates.importance.performance', chip: 'low' },
  important: { label: 'updates.importance.important', chip: 'medium' },
  critical: { label: 'updates.importance.critical', chip: 'critical' },
}
export const UPDATE_MODES: { mode: UpdateMode; label: Key }[] = [
  { mode: 'startup', label: 'updates.mode.startup' },
  { mode: 'remind', label: 'updates.mode.remind' },
  { mode: 'off', label: 'updates.mode.off' },
]

type Phase =
  | { kind: 'idle' }
  | { kind: 'ask' }
  | { kind: 'items'; items: UpdateItem[] }
  | { kind: 'working'; text: string }
  | { kind: 'restart' }
  | { kind: 'message'; text: string }

interface Props {
  app: AppState
  settings: SettingsState
}

export function UpdateWindow({ app, settings }: Props) {
  const { settings: s, set } = settings
  const { refreshModuleFiles, linuxProfile, runQueuedTour } = app
  const [phase, setPhase] = useState<Phase>({ kind: 'idle' })
  // True once the start (question, module installs, check) has run.
  const [settled, setSettled] = useState(false)
  const lang = s.language === 'pl' ? 'pl' : 'en'
  const text = (value: Text) => value[lang] || value.pl
  const name = useCallback(
    (id: string) => (id === 'core' ? 'POSMA' : (moduleById(id, linuxProfile)?.name ?? id)),
    [linuxProfile],
  )

  /** Installs modules one after another, showing which; resolves to the failures. */
  const installAll = useCallback(
    async (ids: string[]): Promise<string[]> => {
      const errors: string[] = []
      for (const [i, id] of ids.entries()) {
        setPhase({ kind: 'working', text: t('updates.installing', { name: name(id), n: i + 1, total: ids.length }) })
        try {
          await installModule(id)
        } catch (e) {
          errors.push(`${name(id)}: ${installError(e)}`)
        }
      }
      await refreshModuleFiles()
      return errors
    },
    [name, refreshModuleFiles],
  )

  const showErrors = (errors: string[]) =>
    setPhase(errors.length ? { kind: 'message', text: t('updates.modules.failed', { errors: errors.join('; ') }) } : { kind: 'idle' })

  const check = useCallback(
    async (manual: boolean) => {
      try {
        // An explicit check shows skipped versions too: the user asked what there is.
        const items = await invoke<UpdateItem[]>('update_check', { skipped: manual ? {} : s.skippedVersions })
        set('lastUpdateCheck', Date.now())
        if (items.length) setPhase({ kind: 'items', items })
        else setPhase(manual ? { kind: 'message', text: t('updates.latest') } : { kind: 'idle' })
      } catch (e) {
        // On its own, a failed check stays quiet until the next start.
        setPhase(manual ? { kind: 'message', text: t('updates.failed', { error: String(e) }) } : { kind: 'idle' })
      }
    },
    [s.skippedVersions, set],
  )

  /**
   * The first start of a new core: modules turned on but not on disk (an
   * update from 0.3, which carried them), those the window left waiting
   * for this core, and those below its minimum. Remembered only once done,
   * so a start without network tries again next time.
   */
  const modulesForNewCore = useCallback(async () => {
    const version = await getVersion()
    if (localStorage.getItem(LAST_VERSION_KEY) === version) return
    const waiting = JSON.parse(localStorage.getItem(WAITING_KEY) ?? '[]') as string[]
    const due = await invoke<string[]>('modules_due', { enabled: [...app.installedSet], waiting })
    const errors = await installAll(due)
    localStorage.setItem(LAST_VERSION_KEY, version)
    localStorage.removeItem(WAITING_KEY)
    showErrors(errors)
  }, [app.installedSet, installAll])

  // The start runs once, with the functions of that moment.
  const start = useRef(async (mode: UpdateMode) => {
    await modulesForNewCore().catch(() => setPhase({ kind: 'idle' }))
    if (mode === 'startup') await check(false)
    setSettled(true)
  })

  useEffect(() => {
    if (!s.updatesAsked) setPhase({ kind: 'ask' })
    else void start.current(s.updates)
    // Once per start, with the settings it began with.
  }, [])

  // The tour asked for in onboarding opens only once this window has nothing more to show.
  useEffect(() => {
    if (settled && phase.kind === 'idle') runQueuedTour()
  }, [settled, phase.kind, runQueuedTour])

  useEffect(() => {
    const manual = () => void check(true)
    window.addEventListener(CHECK_UPDATES_EVENT, manual)
    return () => window.removeEventListener(CHECK_UPDATES_EVENT, manual)
  }, [check])

  function answer(mode: UpdateMode) {
    set('updates', mode)
    set('updatesAsked', true)
    setPhase({ kind: 'idle' })
    void start.current(mode)
  }

  function skip(item: UpdateItem, items: UpdateItem[]) {
    set('skippedVersions', { ...s.skippedVersions, [item.id]: item.new })
    const rest = items.filter((i) => i !== item)
    setPhase(rest.length ? { kind: 'items', items: rest } : { kind: 'idle' })
  }

  /** A critical update asks once more, showing what it fixes. */
  async function later(items: UpdateItem[]) {
    const reasons = items
      .filter((i) => i.importance === 'critical')
      .flatMap((i) => i.notes.map((n) => n.reason))
      .filter((r): r is Text => r !== null)
      .map(text)
    if (reasons.length && !(await confirmAction(t('updates.critical.confirm', { reason: reasons.join(' ') })))) return
    setPhase({ kind: 'idle' })
  }

  /** Modules that run on this core first, then the core, which restarts POSMA. */
  async function updateNow(items: UpdateItem[]) {
    const errors = await installAll(items.filter((i) => i.id !== 'core' && !i.waitsForCore).map((i) => i.id))
    if (!items.some((i) => i.id === 'core')) return showErrors(errors)
    localStorage.setItem(WAITING_KEY, JSON.stringify(items.filter((i) => i.waitsForCore).map((i) => i.id)))
    setPhase({ kind: 'working', text: t('updates.installing-core') })
    try {
      // On Windows and macOS POSMA restarts before this returns.
      await invoke('update_install_core')
      setPhase({ kind: 'restart' })
    } catch (e) {
      if (String(e) !== 'manual') return setPhase({ kind: 'message', text: t('updates.failed', { error: String(e) }) })
      await openReleases().catch(() => undefined)
      setPhase({ kind: 'message', text: t('updates.manual') })
    }
  }

  const close = () => setPhase({ kind: 'idle' })
  const stay = () => undefined

  switch (phase.kind) {
    case 'idle':
      return null
    case 'ask':
      return (
        <Modal onClose={stay} cardClassName="glass modal-card">
          <h3>{t('updates.ask.title')}</h3>
          <p className="updates-desc">{t('updates.ask.desc')}</p>
          <div className="updates-choices">
            {UPDATE_MODES.map(({ mode, label }) => (
              <button key={mode} className="btn btn-ghost" onClick={() => answer(mode)}>{t(label)}</button>
            ))}
          </div>
        </Modal>
      )
    case 'working':
      return (
        <Modal onClose={stay} cardClassName="glass modal-card">
          <h3>{t('updates.working.title')}</h3>
          <p className="updates-desc" role="status">{phase.text}</p>
        </Modal>
      )
    case 'restart':
      return (
        <Modal onClose={close} cardClassName="glass modal-card">
          <h3>{t('updates.restart.title')}</h3>
          <p className="updates-desc">{t('updates.restart.desc')}</p>
          <div className="updates-actions">
            <button className="btn btn-ghost" onClick={close}>{t('updates.close')}</button>
            <button className="btn btn-primary" onClick={() => void invoke('app_restart')}>{t('updates.restart')}</button>
          </div>
        </Modal>
      )
    case 'message':
      return (
        <Modal onClose={close} cardClassName="glass modal-card">
          <p role="status">{phase.text}</p>
          <div className="updates-actions">
            <button className="btn btn-primary" onClick={close}>{t('updates.close')}</button>
          </div>
        </Modal>
      )
    case 'items': {
      const { items } = phase
      return (
        <Modal onClose={() => void later(items)} cardClassName="glass modal-card">
          <h3>{t('updates.title')}</h3>
          <ul className="updates-list">
            {items.map((item) => {
              const tag = IMPORTANCE[item.importance]
              return (
                <li key={item.id} className="updates-item">
                  <div className="updates-item__head">
                    <span className="updates-item__name">{name(item.id)}</span>
                    <span className="mono updates-desc">{item.current} → {item.new}</span>
                    <span className={`chip ${tag.chip}`}>{t(tag.label)}</span>
                  </div>
                  {item.waitsForCore && <p className="updates-desc">{t('updates.after-core')}</p>}
                  {item.notes.map((note) => (
                    <div key={note.version} className="updates-note">
                      <span className="mono">{note.version}</span> {text(note.notes)}
                      {note.reason && (
                        <p className="updates-note__reason">{t('updates.reason')}: {text(note.reason)}</p>
                      )}
                    </div>
                  ))}
                  {item.importance !== 'critical' && (
                    <button className="btn btn-ghost btn-mini" onClick={() => skip(item, items)}>{t('updates.skip')}</button>
                  )}
                </li>
              )
            })}
          </ul>
          <div className="updates-actions">
            <button className="btn btn-ghost" onClick={() => void later(items)}>{t('updates.later')}</button>
            <button className="btn btn-primary" onClick={() => void updateNow(items)}>{t('updates.now')}</button>
          </div>
        </Modal>
      )
    }
  }
}
