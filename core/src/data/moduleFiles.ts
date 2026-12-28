/**
 * Module files on disk: the installer carries none of them, so turning a
 * module on downloads the newest version this core runs, and turning it
 * off deletes it (core/src-tauri/src/install.rs).
 */
import { invoke } from '@tauri-apps/api/core'
import { message } from '@tauri-apps/plugin-dialog'
import { vaultCall, vaultStart } from '../views/modules/vaultApi'
import { t } from '../i18n'

export const DISK_MAP_VIEW_KEY = 'posma.diskmap.viewMode'
export const GRUB_KEEP_BACKUPS_KEY = 'posma.grub.keepBackups.v1'

/** What a module keeps in this window's storage, cleared when it is removed with its data. */
const STORED_SETTINGS: Record<string, string[]> = {
  'disk-map': [DISK_MAP_VIEW_KEY],
  'grub-editor': [GRUB_KEEP_BACKUPS_KEY],
}

/** Every module this build can download, and its installed version: null when not on disk. */
export function moduleFiles(): Promise<Record<string, string | null>> {
  return invoke('module_files')
}

/** Installs a module, or updates it to the newest version this core runs; resolves to that version. */
export function installModule(id: string): Promise<string> {
  return invoke('module_install', { id })
}

/** A failed install in words: the core answers two cases with a code, everything else with a message. */
export function installError(error: unknown): string {
  const text = String(error)
  if (text === 'needs-core') return t('module.needs-core')
  if (text === 'unavailable') return t('module.unavailable')
  return text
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
    // Only the vault's own program can look at the vault and its key, so it comes back for that.
    if (!onDisk) await installModule('vault')
    await vaultStart()
    const { initialized } = await vaultCall<{ initialized: boolean }>({ cmd: 'status' })
    if (initialized) {
      // A vault is destroyed only with its PIN, and this has nowhere to ask for it.
      await message(t('manager.remove.vault-first'), { title: 'POSMA', kind: 'warning' })
      return false
    }
    await vaultCall<boolean>({ cmd: 'drop_key' })
  }
  if (withData) for (const key of STORED_SETTINGS[id] ?? []) localStorage.removeItem(key)
  await invoke('module_remove', { id })
  return true
}
