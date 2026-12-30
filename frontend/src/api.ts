import type { BeginAuthResult, BootstrapData, PluginSettings, SiwcSlotView, VerifyResult } from './types'

async function request<T>(method: 'GET' | 'POST', path: string, body?: unknown): Promise<T> {
  const host = window.codexProxyPlugin
  if (!host || host.version !== 2 || typeof host.request !== 'function') {
    throw new Error('请从 Codex Proxy RS 的插件管理页面打开本扩展')
  }
  const [rawRoute, rawQuery] = path.split('?')
  const route = rawRoute.replace(/^\/+/, '')
  const reply = await host.request({
    method,
    path: route,
    query: rawQuery ?? '',
    ...(method === 'POST'
      ? { contentType: 'application/json', body: JSON.stringify(body ?? {}) }
      : {}),
  })
  const text = new TextDecoder().decode(reply.body)
  let parsed: Record<string, unknown> = {}
  try {
    parsed = text ? JSON.parse(text) : {}
  } catch {
    throw new Error(`接口返回非 JSON（HTTP ${reply.status}）`)
  }
  const errObj = parsed.error
  const errMsg = typeof errObj === 'string'
    ? errObj
    : (errObj && typeof errObj === 'object' && typeof (errObj as Record<string, unknown>).message === 'string')
      ? String((errObj as Record<string, unknown>).message)
      : (typeof parsed.message === 'string' ? parsed.message : '')
  if (reply.status < 200 || reply.status >= 300 || errMsg) {
    throw new Error(errMsg || `请求失败（HTTP ${reply.status}）`)
  }
  return parsed as T
}

export const api = {
  bootstrap: () => request<BootstrapData>('GET', 'api/bootstrap'),
  saveSettings: (settings: PluginSettings) =>
    request<{ ok: boolean; settings: PluginSettings }>('POST', 'api/settings', settings),
  beginAuth: (payload: { accountId: string; agentName?: string; forceNew?: boolean }) =>
    request<BeginAuthResult>('POST', 'api/siwc/begin', payload),
  completeAuth: (payload: { sessionId: string; callbackUrl: string; autoVerify?: boolean; autoEnable?: boolean }) =>
    request<{
      ok: boolean
      slot: SiwcSlotView
      verifyResult?: { eligibility: SiwcSlotView['eligibility']; statusCode: number; message: string; slot: SiwcSlotView } | null
      verifyError?: string | null
      adapterSynced?: boolean
      syncError?: string | null
    }>('POST', 'api/siwc/complete', payload),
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
