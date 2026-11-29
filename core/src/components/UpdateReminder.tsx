import { useState } from 'react'
import { openUrl } from '@tauri-apps/plugin-opener'
import type { Reminders } from '../state/settings'
import { t } from '../i18n'

/**
 * POSMA never goes online itself, so it cannot know a new version is out.
 * Instead it reminds the user to look, and looking opens the releases page
 * in their own browser: the one request is theirs, made when they choose.
 */
// Not /releases/latest: GitHub skips pre-releases there, and every release so far is one.
const RELEASES_URL = 'https://github.com/KosmaBB/Posma/releases'
const KEY = 'posma.update-check.v1'
const DAY_MS = 86_400_000
const EVERY_DAYS: Record<Reminders, number | null> = { off: null, normal: 30, aggressive: 7 }

/** When the user last looked; a first run counts as having just looked, so a fresh install does not nag. */
function lastCheck(): number {
  try {
    const stored = Number(localStorage.getItem(KEY))
    if (stored > 0) return stored
    localStorage.setItem(KEY, String(Date.now()))
  } catch {
    /* storage unavailable: no reminder this run rather than one every run */
  }
  return Date.now()
}

export async function openReleases(): Promise<void> {
  await openUrl(RELEASES_URL)
  try {
    localStorage.setItem(KEY, String(Date.now()))
  } catch {
    /* the page opened; the reminder may come back early, which is harmless */
  }
}

/** A corner note once the interval has passed. "Later" hides it until the next start. */
export function UpdateReminder({ reminders }: { reminders: Reminders }) {
  const [last] = useState(lastCheck)
  const [hidden, setHidden] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const every = EVERY_DAYS[reminders]
  const days = Math.floor((Date.now() - last) / DAY_MS)
  if (hidden || every === null || days < every) return null

  async function check() {
    try {
      await openReleases()
      setHidden(true)
    } catch (e) {
      setError(String(e))
    }
  }

  return (
    <aside className="update-reminder" role="status" aria-label={t('update.title')}>
      <div className="st-name">{t('update.title')}</div>
      <div className="st-desc">{t('update.desc', { n: days })}</div>
      {error && <div className="xc-error">{error}</div>}
      <div className="update-reminder__actions">
        <button className="btn btn-ghost btn-mini" onClick={() => setHidden(true)}>{t('update.later')}</button>
        <button className="btn btn-primary btn-mini" onClick={check}>{t('update.check')}</button>
      </div>
    </aside>
  )
}
