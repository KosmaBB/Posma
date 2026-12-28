import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

type ApiResponse<T> = { ok: true; data: T } | { ok: false; error: string }

export async function vaultStart(): Promise<void> {
  await invoke('vault_start')
}

export async function vaultStop(): Promise<void> {
  await invoke('vault_stop')
}

/** Every vault action goes through the one long-lived sidecar process — see modules/vault/src/main.rs for the command list. */
export async function vaultCall<T>(payload: Record<string, unknown>): Promise<T> {
  const res = await invoke<ApiResponse<T>>('vault_request', { payload })
  if (!res.ok) throw new Error(res.error)
  return res.data
}

export interface PickedFile {
  /** Goes into the request's `path`: the core swaps it for the file. A path typed here is refused. */
  token: string
  /** To show to the user. */
  path: string
}

/** The system's open or save dialog, shown by the core; null when the user cancelled. */
export function vaultPick(opts: { write: boolean; title: string; fileName?: string; filters?: { name: string; extensions: string[] }[] }): Promise<PickedFile | null> {
  return invoke<PickedFile | null>('vault_pick', { write: opts.write, title: opts.title, fileName: opts.fileName ?? null, filters: opts.filters ?? null })
}

/** Keeps an open vault from locking while the user works in it without asking it anything. */
export function vaultTouch(): void {
  invoke('vault_touch').catch(() => {})
}

/** Calls `handler` whenever the vault locks — by hand, after 5 idle minutes, or from the other window. Returns the unsubscribe. */
export function onVaultLocked(handler: () => void): () => void {
  const stop = listen('vault-locked', handler)
  return () => {
    stop.then((unlisten) => unlisten()).catch(() => {})
  }
}
