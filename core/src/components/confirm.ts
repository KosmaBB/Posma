import { confirm } from '@tauri-apps/plugin-dialog'
import { t } from '../i18n'

/**
 * Asks before something that cannot be undone, and waits for the answer.
 *
 * `window.confirm` must not be used for this. The dialog plugin replaces it
 * with an async function that invokes a `confirm` command the plugin no
 * longer has, so a call returns a promise that rejects. A promise is
 * truthy: `if (!window.confirm(...)) return` let every action straight
 * through, with no dialog shown at all.
 */
export function confirmAction(message: string): Promise<boolean> {
  return confirm(message, { title: 'POSMA', kind: 'warning', okLabel: t('common.yes'), cancelLabel: t('common.cancel') })
}

/**
 * Runs a Windows change that needs a restore point. Windows makes at most one
 * a day; when one was already made, the core refuses until the person agrees
 * to go ahead on that earlier point, and `null` means they did not.
 */
export async function withRestorePoint<T>(run: (allowRecent: boolean) => Promise<T>): Promise<T | null> {
  try {
    return await run(false)
  } catch (e) {
    if (!String(e).includes('POSMA-RECENT-RESTORE-POINT')) throw e
    if (!(await confirmAction(t('restore-point.recent')))) return null
    return run(true)
  }
}
