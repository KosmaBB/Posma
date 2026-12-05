/**
 * Module files on disk: the installer carries none of them, so turning a
 * module on downloads it and turning it off deletes it
 * (core/src-tauri/src/install.rs).
 */
import { invoke } from '@tauri-apps/api/core'
import { message } from '@tauri-apps/plugin-dialog'
import { confirmAction } from '../components/confirm'
import { vaultCall, vaultStart } from '../views/modules/vaultApi'
import { t } from '../i18n'

export const DISK_MAP_VIEW_KEY = 'posma.diskmap.viewMode'
export const GRUB_KEEP_BACKUPS_KEY = 'posma.grub.keepBackups.v1'

/** What a module keeps in this window's storage, cleared when it is removed with its data. */
const STORED_SETTINGS: Record<string, string[]> = {
  'disk-map': [DISK_MAP_VIEW_KEY],
  'grub-editor': [GRUB_KEEP_BACKUPS_KEY],
}

/** Every module this build can download, and whether its file is on disk. */
export function moduleFiles(): Promise<Record<string, boolean>> {
  return invoke('module_files')
}

export function installModule(id: string): Promise<void> {
  return invoke('module_install', { id })
}

/**
 * Deletes a module's file, first asking whether its settings and data go
 * with it when it has any. False when the user backed out.
 */
export async function removeModule(id: string, name: string, onDisk: boolean): Promise<boolean> {
  let withData = false
  if (id === 'vault' || id in STORED_SETTINGS) {
    const buttons = { yes: t('manager.remove.with-data'), no: t('manager.remove.module-only'), cancel: t('common.cancel') }
    const ask = id === 'vault' ? t('manager.remove.ask.vault') : t('manager.remove.ask', { name })
    const answer = await message(ask, { title: 'POSMA', kind: 'warning', buttons })
    // The plugin answers with the button's role or, on some systems, its label.
    if (answer === 'Cancel' || answer === buttons.cancel) return false
    withData = answer === 'Yes' || answer === buttons.yes
  }
  if (withData && id === 'vault') {
    if (!(await confirmAction(t('view.vault.wipe.confirm')))) return false
    // Only the vault's own program can delete its key, so it comes back for that.
    if (!onDisk) await installModule('vault')
    await vaultStart()
    await vaultCall<boolean>({ cmd: 'wipe' })
  }
  if (withData) for (const key of STORED_SETTINGS[id] ?? []) localStorage.removeItem(key)
  await invoke('module_remove', { id })
  return true
}
