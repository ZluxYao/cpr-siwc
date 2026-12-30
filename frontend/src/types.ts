export interface PluginBridge {
  version: number
  theme: string
  request(input: {
    method: string
    path: string
    query?: string
    contentType?: string
    body?: string
  }): Promise<{
    status: number
    contentType: string
    body: ArrayBuffer
  }>
}

declare global {
  interface Window {
    codexProxyPlugin?: PluginBridge
  }
}

export type Eligibility = 'unverified' | 'verified' | 'ineligible'

export interface PluginSettings {
  defaultAgentName: string
  verifyModel: string
  refreshLeadSeconds: number
  autoSyncAdapter: boolean
}

export interface CprOpenAiAccount {
  id: string
  name: string
  email?: string | null
  planType?: string | null
  status: string
  enabled: boolean
  authenticationKind: string
  outboundProxyId?: string | null
  outboundProxyName?: string | null
  proxyCountry?: string | null
  groups: string[]
  weight?: number | null
  quota5hUsed?: number | null
  quota5hResetAt?: string | null
  quota5hLimitPercent?: number | null
  quota7dUsed?: number | null
  quota7dResetAt?: string | null
  quota7dLimitPercent?: number | null
  quotaLimitReached?: boolean
}

export interface SiwcSlotView {
  accountId: string
  bound: boolean
  enabled: boolean
  eligibility: Eligibility
  eligibilityError?: string | null
  checkedAtMs?: number | null
  agentName: string
  clientIdPrefix: string
  subjectPrefix: string
  email?: string | null
  expiresAtMs: number
  earliestRefreshAtMs?: number | null
  lastRefreshAtMs?: number | null
  consecutiveRefreshFailures: number
  lastRefreshError?: string | null
  updatedAtMs: number
}

export interface AccountRow {
  account: CprOpenAiAccount
  siwc: SiwcSlotView | null
}

export interface BootstrapData {
  version: string
  instanceId: string
  hasCustomEncryptionKey: boolean
  hasUpstreamBinding: boolean
  responsesEndpoint: string
  settings: PluginSettings
  summary: {
    totalOAuth: number
    bound: number
    enabled: number
    verified: number
    ineligible: number
    orphans: number
  }
  orphanAccountIds: string[]
  items: AccountRow[]
}

export interface BeginAuthResult {
  sessionId: string
  authorizeUrl: string
  isReauth: boolean
  agentName: string
  expiresAtMs: number
}

export interface VerifyResult {
  ok: boolean
  adapterSynced: boolean
  result: {
    eligibility: Eligibility
    statusCode: number
    message: string
    slot: SiwcSlotView
  }
}
