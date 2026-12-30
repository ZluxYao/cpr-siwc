import type { BeginAuthResult, BootstrapData, PluginSettings, SiwcSlotView, VerifyResult } from './types'

function apiUrl(path: string): string {
  const base = window.codexProxyPlugin?.apiBase?.replace(/\/+$/, '')
  if (base) return `${base}/${path.replace(/^\/+/, '')}`
  return `./${path.replace(/^\/+/, '')}`
}

async function request<T>(method: 'GET' | 'POST', path: string, body?: unknown): Promise<T> {
  const resp = await fetch(apiUrl(path), {
    method,
    headers: method === 'POST' ? { 'Content-Type': 'application/json' } : undefined,
    body: method === 'POST' ? JSON.stringify(body ?? {}) : undefined,
  })
  const text = await resp.text()
  let parsed: Record<string, unknown> = {}
  try {
    parsed = text ? JSON.parse(text) : {}
  } catch {
    throw new Error(`接口返回非 JSON（HTTP ${resp.status}）`)
  }
  if (!resp.ok || typeof parsed.error === 'string') {
    throw new Error((parsed.error as string) || (parsed.message as string) || `请求失败（HTTP ${resp.status}）`)
  }
  return parsed as T
}

export const api = {
  bootstrap: () => request<BootstrapData>('GET', 'api/bootstrap'),
  saveSettings: (settings: PluginSettings) =>
    request<{ ok: boolean; settings: PluginSettings }>('POST', 'api/settings', settings),
  beginAuth: (payload: { accountId: string; agentName?: string; forceNew?: boolean }) =>
    request<BeginAuthResult>('POST', 'api/siwc/begin', payload),
  completeAuth: (payload: { sessionId: string; callbackUrl: string }) =>
    request<{ ok: boolean; slot: SiwcSlotView }>('POST', 'api/siwc/complete', payload),
  verify: (payload: { accountId: string; model?: string }) =>
    request<VerifyResult>('POST', 'api/siwc/verify', payload),
  toggle: (payload: { accountId: string; enabled: boolean; force?: boolean }) =>
    request<{ ok: boolean; slot: SiwcSlotView; adapterSynced: boolean; syncError?: string | null }>('POST', 'api/siwc/toggle', payload),
  refresh: (accountId: string) =>
    request<{ ok: boolean; slot: SiwcSlotView }>('POST', 'api/siwc/refresh', { accountId }),
  unbind: (accountId: string) =>
    request<{ ok: boolean; accountId: string; adapterSynced: boolean }>('POST', 'api/siwc/unbind', { accountId }),
  syncAdapter: () =>
    request<{ ok: boolean; configRevision: number; enabledAccountIds: string[] }>('POST', 'api/adapter/sync', {}),
}
