<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { ZButton } from '@codex-proxy/ui/button'
import { ZCheckbox } from '@codex-proxy/ui/checkbox'
import { ZInput } from '@codex-proxy/ui/input'
import { ZSelect } from '@codex-proxy/ui/select'
import { ZSwitch } from '@codex-proxy/ui/switch'
import {
  CheckCircle2,
  CircleAlert,
  Copy,
  ExternalLink,
  KeyRound,
  RefreshCw,
  Settings as SettingsIcon,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  Zap,
} from '@lucide/vue'
import ViewportDialog from './components/ViewportDialog.vue'
import { api } from './api'
import { copyText, selectElementText } from './clipboard'
import { planDisplayName, planSortRank, planStyle, planTierClass } from './plans'
import type { AccountRow, BeginAuthResult, BootstrapData, CprOpenAiAccount, PluginSettings } from './types'

const data = ref<BootstrapData | null>(null)
const loading = ref(false)
const pending = ref('')
const notice = ref('')
const error = ref('')
const nowMs = ref(Date.now())

const keyword = ref('')
const filterMode = ref<'all' | 'enabled' | 'bound' | 'verified' | 'unbound' | 'ineligible'>('all')
const groupFilter = ref('')
const planFilter = ref('')
const sortMode = ref<'name' | 'plan' | 'siwc'>('name')

// Bind / Reauth modal
const authOpen = ref(false)
const authRow = ref<AccountRow | null>(null)
const authAgentName = ref('CPR-SIWC')
const authForceNew = ref(false)
const authAutoVerifyAndEnable = ref(true)
const authSession = ref<BeginAuthResult | null>(null)
const authCallbackUrl = ref('')
const authError = ref('')
const copiedUrl = ref(false)

// Settings modal
const settingsOpen = ref(false)
const settingsDraft = ref<PluginSettings>({
  defaultAgentName: 'CPR-SIWC',
  verifyModel: 'gpt-5.4-mini',
  refreshLeadSeconds: 600,
  autoSyncAdapter: true,
})
const settingsRefreshInput = ref('600')
const settingsError = ref('')

// Unbind confirmation modal
const unbindOpen = ref(false)
const unbindTarget = ref<AccountRow | null>(null)
const unbindError = ref('')

const collator = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' })

const groupOptions = computed(() => {
  const rows = data.value?.items ?? []
  const counts = new Map<string, number>()
  let ungrouped = 0
  for (const r of rows) {
    if (!r.account.groups.length) {
      ungrouped++
    } else {
      for (const g of r.account.groups) {
        counts.set(g, (counts.get(g) ?? 0) + 1)
      }
    }
  }
  const sortedGroups = Array.from(counts.entries()).sort((a, b) => collator.compare(a[0], b[0]))
  const opts = [{ value: '', label: '全部分组' }]
  for (const [g, c] of sortedGroups) {
    opts.push({ value: g, label: `${g} (${c})` })
  }
  if (ungrouped > 0) {
    opts.push({ value: '__ungrouped__', label: `未分组 (${ungrouped})` })
  }
  return opts
})

const planOptions = computed(() => {
  const rows = data.value?.items ?? []
  const seen = new Map<string, number>()
  for (const r of rows) {
    const key = r.account.planType || 'unknown'
    seen.set(key, (seen.get(key) ?? 0) + 1)
  }
  const sorted = Array.from(seen.entries()).sort((a, b) =>
    planSortRank(a[0]).localeCompare(planSortRank(b[0])),
  )
  return [
    { value: '', label: '全部订阅' },
    ...sorted.map(([p, c]) => ({ value: p, label: `${planDisplayName(p)} (${c})` })),
  ]
})

const sortOptions = [
  { value: 'name', label: '名称排序（同哨兵）' },
  { value: 'plan', label: '按订阅档位排序' },
  { value: 'siwc', label: 'SIWC 状态优先' },
]

function siwcStatusRank(row: AccountRow): number {
  if (!row.siwc) return 4
  if (row.siwc.enabled && row.siwc.eligibility !== 'ineligible') return 0
  if (row.siwc.eligibility === 'verified') return 1
  if (row.siwc.eligibility === 'unverified') return 2
  return 3
}

const filteredRows = computed(() => {
  const rows = data.value?.items ?? []
  const kw = keyword.value.trim().toLowerCase()
  const filtered = rows.filter(r => {
    if (filterMode.value === 'enabled' && !(r.siwc?.enabled && r.siwc.eligibility !== 'ineligible')) return false
    if (filterMode.value === 'bound' && !r.siwc) return false
    if (filterMode.value === 'verified' && r.siwc?.eligibility !== 'verified') return false
    if (filterMode.value === 'unbound' && r.siwc) return false
    if (filterMode.value === 'ineligible' && r.siwc?.eligibility !== 'ineligible') return false

    if (groupFilter.value) {
      if (groupFilter.value === '__ungrouped__') {
        if (r.account.groups.length > 0) return false
      } else if (!r.account.groups.includes(groupFilter.value)) {
        return false
      }
    }

    if (planFilter.value) {
      const p = r.account.planType || 'unknown'
      if (p !== planFilter.value) return false
    }

    if (!kw) return true
    const hay = [
      r.account.email,
      r.account.name,
      r.account.id,
      r.account.planType,
      planDisplayName(r.account.planType),
      r.account.outboundProxyName,
      r.account.proxyCountry,
      ...r.account.groups,
      r.siwc?.agentName,
    ]
      .filter(Boolean)
      .join(' ')
      .toLowerCase()
    return hay.includes(kw)
  })

  return [...filtered].sort((a, b) => {
    const nameA = a.account.name || a.account.email || a.account.id
    const nameB = b.account.name || b.account.email || b.account.id
    if (sortMode.value === 'plan') {
      const pCmp = planSortRank(a.account.planType).localeCompare(planSortRank(b.account.planType))
      if (pCmp !== 0) return pCmp
      return collator.compare(nameA, nameB)
    }
    if (sortMode.value === 'siwc') {
      const sCmp = siwcStatusRank(a) - siwcStatusRank(b)
      if (sCmp !== 0) return sCmp
      return collator.compare(nameA, nameB)
    }
    return collator.compare(nameA, nameB)
  })
})

function accountInitial(a: CprOpenAiAccount): string {
  const s = (a.email || a.name || a.id || '?').trim()
  return s ? s[0].toUpperCase() : '?'
}

function countryFlag(code: string | null | undefined): string {
  const cc = (code || '').trim().toUpperCase()
  if (!/^[A-Z]{2}$/.test(cc)) return ''
  return String.fromCodePoint(0x1f1e6 + cc.charCodeAt(0) - 65, 0x1f1e6 + cc.charCodeAt(1) - 65)
}

function quotaTone(used: number): string {
  return used >= 95 ? 'danger' : used >= 75 ? 'warning' : 'success'
}

function formatResetShort(iso: string | null | undefined, now: number): string {
  if (!iso) return ''
  const ts = Date.parse(iso)
  if (!Number.isFinite(ts)) return ''
  const diff = ts - now
  if (diff <= 0) return '已重置'
  const mins = Math.ceil(diff / 60_000)
  if (mins < 60) return `${mins}m`
  const hours = Math.floor(mins / 60)
  const remM = mins % 60
  if (hours < 24) return remM ? `${hours}h${remM}m` : `${hours}h`
  const days = Math.floor(hours / 24)
  const remH = hours % 24
  return remH ? `${days}天${remH}h` : `${days}天`
}

function accountStatusInfo(a: CprOpenAiAccount): { text: string; tone: string } {
  if (!a.enabled) return { text: '已停用', tone: 'tone-neutral' }
  switch (a.status) {
    case 'normal':
      return { text: '正常', tone: 'tone-success' }
    case 'quota_paused':
      return { text: '额度暂停', tone: 'tone-warning' }
    case 'quota_exhausted':
      return { text: '额度耗尽', tone: 'tone-warning' }
    case 'rate_limited':
      return { text: '限流中', tone: 'tone-warning' }
    case 'error':
      return { text: '异常', tone: 'tone-danger' }
    default:
      return { text: a.status || '正常', tone: 'tone-info' }
  }
}

function groupPillTone(name: string): string {
  const s = name.toLowerCase()
  if (s.includes('降智') || s.includes('隔离') || s.includes('degrad') || s.includes('quarantine') || s.includes('bad')) {
    return 'is-degraded'
  }
  if (s.includes('正常') || s.includes('normal') || s.includes('主力') || s.includes('健康')) {
    return 'is-normal'
  }
  return ''
}

function formatRemaining(expiresAtMs: number): string {
  const diff = expiresAtMs - nowMs.value
  if (diff <= 0) return '已过期'
  const mins = Math.ceil(diff / 60_000)
  if (mins < 60) return `${mins}m 后过期`
  const hours = Math.floor(mins / 60)
  const remM = mins % 60
  if (hours < 24) return remM ? `${hours}h${remM}m 后过期` : `${hours}h 后过期`
  const days = Math.floor(hours / 24)
  const remH = hours % 24
  return remH ? `${days}天${remH}h 后过期` : `${days}天 后过期`
}

function formatTime(ms?: number | null): string {
  if (!ms) return '—'
  return new Date(ms).toLocaleString('zh-CN', { hour12: false })
}

function eligibilityLabel(row: AccountRow): { text: string; tone: string } {
  if (!row.siwc) return { text: '未绑定', tone: '' }
  switch (row.siwc.eligibility) {
    case 'verified':
      return { text: '资格已通过', tone: 'tone-green' }
    case 'ineligible':
      return { text: '403 不可用', tone: 'tone-danger' }
    default:
      return { text: '待验证资格', tone: 'tone-warning' }
  }
}

function patchLocalSlot(accountId: string, nextSlot: AccountRow['siwc']) {
  if (!data.value) return
  for (const item of data.value.items) {
    if (item.account.id === accountId) {
      item.siwc = nextSlot
      break
    }
  }
  const boundSlots = data.value.items.map(i => i.siwc).filter((s): s is NonNullable<AccountRow['siwc']> => !!s)
  data.value.summary = {
    ...data.value.summary,
    bound: boundSlots.length,
    enabled: boundSlots.filter(s => s.enabled && s.eligibility !== 'ineligible').length,
    verified: boundSlots.filter(s => s.eligibility === 'verified').length,
    ineligible: boundSlots.filter(s => s.eligibility === 'ineligible').length,
  }
}

async function reloadBootstrapSettled(delayMs = 0) {
  if (delayMs > 0) await new Promise(r => setTimeout(r, delayMs))
  try {
    data.value = await api.bootstrap()
    nowMs.value = Date.now()
  } catch {
    // Plugin may still be finishing a hot-reload after syncNonce++; retry once quietly.
    await new Promise(r => setTimeout(r, 900))
    try {
      data.value = await api.bootstrap()
      nowMs.value = Date.now()
    } catch { /* keep optimistic local snapshot */ }
  }
}

async function loadBootstrap(silent = false) {
  if (!silent) loading.value = true
  error.value = ''
  try {
    data.value = await api.bootstrap()
    nowMs.value = Date.now()
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    if (!silent) loading.value = false
  }
}

function openAuthModal(row: AccountRow, forceNew = false) {
  authRow.value = row
  authAgentName.value = row.siwc?.agentName || data.value?.settings.defaultAgentName || 'CPR-SIWC'
  authForceNew.value = forceNew
  authAutoVerifyAndEnable.value = true
  authSession.value = null
  authCallbackUrl.value = ''
  authError.value = ''
  copiedUrl.value = false
  authOpen.value = true
}

async function generateAuthUrl() {
  const row = authRow.value
  if (!row) return
  authError.value = ''
  pending.value = 'begin-auth'
  try {
    authSession.value = await api.beginAuth({
      accountId: row.account.id,
      agentName: authAgentName.value.trim() || undefined,
      forceNew: authForceNew.value,
    })
  } catch (e) {
    authError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function copyAuthorizeUrl() {
  if (!authSession.value?.authorizeUrl) return
  const ok = await copyText(authSession.value.authorizeUrl)
  if (ok) {
    authError.value = ''
    copiedUrl.value = true
    setTimeout(() => { copiedUrl.value = false }, 2000)
  } else {
    authError.value = '浏览器限制了自动复制，请点击上方链接框一键全选后按 Ctrl+C / ⌘C 复制。'
  }
}

function openAuthorizeTab() {
  if (!authSession.value?.authorizeUrl) return
  window.open(authSession.value.authorizeUrl, '_blank', 'noopener,noreferrer')
}

async function submitCallback() {
  if (!authSession.value) return
  const cb = authCallbackUrl.value.trim()
  if (!cb) {
    authError.value = '请粘贴浏览器跳转后的完整回调地址（http://127.0.0.1:1455/auth/callback?...）。'
    return
  }
  authError.value = ''
  pending.value = 'complete-auth'
  try {
    const auto = authAutoVerifyAndEnable.value
    const res = await api.completeAuth({
      sessionId: authSession.value.sessionId,
      callbackUrl: cb,
      autoVerify: auto,
      autoEnable: auto,
    })
    const email = authRow.value?.account.email || authRow.value?.account.name || ''
    const acctId = authRow.value?.account.id
    if (acctId) patchLocalSlot(acctId, res.slot)
    authOpen.value = false
    void reloadBootstrapSettled(res.adapterSynced ? 700 : 150)
    if (res.verifyResult?.eligibility === 'verified') {
      if (res.slot.enabled) {
        notice.value = res.syncError
          ? `${email} 已完成 SIWC 绑定、资格验证通过并开启通道，但同步适配器失败：${res.syncError}（请点击右上角「同步适配器」）。`
          : `${email} 已完成 SIWC 绑定、资格验证通过并自动开启 SIWC 推理通道${res.adapterSynced ? '（适配器已热更新生效）' : ''}。`
      } else {
        notice.value = `${email} 已完成 SIWC 绑定且资格验证通过，可随时切换开启 SIWC 通道。`
      }
    } else if (res.verifyResult?.eligibility === 'ineligible') {
      error.value = `${email} 已保存 SIWC 凭据，但自动资格验证返回 403 不可用：${res.verifyResult.message}（已保持原生 Codex OA 通道）。`
    } else if (res.verifyError) {
      notice.value = `${email} 已保存 SIWC 凭据，但自动资格验证出错：${res.verifyError}（可稍后点击「验证资格」重试）。`
    } else {
      notice.value = `已为 ${email} 完成 SIWC 凭据绑定（默认未开启，请点「验证资格」确认非 403 后再切换通道）。`
    }
  } catch (e) {
    authError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function verifyAccount(row: AccountRow) {
  error.value = ''
  notice.value = ''
  pending.value = `verify:${row.account.id}`
  try {
    const res = await api.verify({ accountId: row.account.id })
    await loadBootstrap(true)
    if (res.result.eligibility === 'verified') {
      notice.value = `${row.account.email || row.account.name}：${res.result.message}`
    } else {
      error.value = `${row.account.email || row.account.name}：${res.result.message}`
    }
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function toggleAccount(row: AccountRow, nextEnabled: boolean) {
  error.value = ''
  notice.value = ''
  pending.value = `toggle:${row.account.id}`
  try {
    const res = await api.toggle({ accountId: row.account.id, enabled: nextEnabled })
    patchLocalSlot(row.account.id, res.slot)
    void reloadBootstrapSettled(res.adapterSynced ? 700 : 150)
    const label = row.account.email || row.account.name
    if (res.syncError) {
      notice.value = `已${nextEnabled ? '开启' : '关闭'} ${label} 的 SIWC 通道，但自动同步适配器失败：${res.syncError}（请点击右上角「同步适配器」）。`
    } else {
      notice.value = `已${nextEnabled ? '开启' : '关闭'} ${label} 的 SIWC 通道${res.adapterSynced ? '，适配器已自动热更新生效' : ''}。`
    }
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function refreshAccount(row: AccountRow) {
  error.value = ''
  notice.value = ''
  pending.value = `refresh:${row.account.id}`
  try {
    await api.refresh(row.account.id)
    await loadBootstrap(true)
    notice.value = `已刷新 ${row.account.email || row.account.name} 的 SIWC 访问令牌。`
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

function openUnbind(row: AccountRow) {
  unbindTarget.value = row
  unbindError.value = ''
  unbindOpen.value = true
}

async function confirmUnbind() {
  const row = unbindTarget.value
  if (!row) return
  unbindError.value = ''
  pending.value = `unbind:${row.account.id}`
  try {
    await api.unbind(row.account.id)
    unbindOpen.value = false
    await loadBootstrap(true)
    notice.value = `已解绑 ${row.account.email || row.account.name} 的 SIWC 凭据（CPR 原生 Codex OAuth 账号保留不变）。`
  } catch (e) {
    unbindError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function syncAdapterNow() {
  error.value = ''
  notice.value = ''
  pending.value = 'sync-adapter'
  try {
    const res = await api.syncAdapter()
    await loadBootstrap(true)
    notice.value = `已同步 upstream_adapter 绑定（当前接管 ${res.enabledAccountIds.length} 个 SIWC 账号，配置版本 r${res.configRevision}）。`
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

function openSettings() {
  const cur = data.value?.settings
  settingsDraft.value = {
    defaultAgentName: cur?.defaultAgentName || 'CPR-SIWC',
    verifyModel: cur?.verifyModel || 'gpt-5.4-mini',
    refreshLeadSeconds: cur?.refreshLeadSeconds ?? 600,
    autoSyncAdapter: cur?.autoSyncAdapter ?? true,
  }
  settingsRefreshInput.value = String(settingsDraft.value.refreshLeadSeconds)
  settingsError.value = ''
  settingsOpen.value = true
}

async function submitSettings() {
  settingsError.value = ''
  const lead = Number(settingsRefreshInput.value.trim())
  if (!Number.isInteger(lead) || lead < 60 || lead > 3600) {
    settingsError.value = '提前刷新余量须为 60–3600 的整数秒。'
    return
  }
  pending.value = 'save-settings'
  try {
    await api.saveSettings({
      ...settingsDraft.value,
      defaultAgentName: settingsDraft.value.defaultAgentName.trim() || 'CPR-SIWC',
      verifyModel: settingsDraft.value.verifyModel.trim() || 'gpt-5.4-mini',
      refreshLeadSeconds: lead,
    })
    settingsOpen.value = false
    await loadBootstrap(true)
    notice.value = '已保存 SIWC 插件设置。'
  } catch (e) {
    settingsError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

let clockTimer: number | undefined
onMounted(() => {
  void loadBootstrap()
  clockTimer = window.setInterval(() => {
    nowMs.value = Date.now()
  }, 60_000)
})
onUnmounted(() => {
  if (clockTimer !== undefined) window.clearInterval(clockTimer)
})
</script>

<template>
  <main class="page">
    <header class="topbar">
      <div>
        <div class="title-block">
          <h1>CPR SIWC 双授权</h1>
          <span v-if="data" class="ver-tag">v{{ data.version }}</span>
        </div>
        <p class="subtitle">
          挂载于 CPR 现有 OpenAI OAuth 账号：OA 保留额度与套餐同步，SIWC 独立加密托管并经 <span class="mono">upstream_adapter</span> 转发 <span class="mono">/v1/responses</span>。
        </p>
      </div>
      <div class="topbar-actions">
        <ZButton :loading="pending === 'sync-adapter'" :disabled="!!pending" @click="syncAdapterNow">
          <template #icon><Zap :size="15" /></template>
          同步适配器
        </ZButton>
        <ZButton :disabled="!!pending" @click="openSettings">
          <template #icon><SettingsIcon :size="15" /></template>
          插件设置
        </ZButton>
        <ZButton :loading="loading" :disabled="!!pending" @click="loadBootstrap()">
          <template #icon><RefreshCw :size="15" /></template>
          刷新
        </ZButton>
      </div>
    </header>

    <div v-if="data && !data.hasUpstreamBinding" class="notice tone-warning" role="status">
      <ShieldAlert :size="16" />
      <span>
        当前插件实例尚未绑定 <b>upstream_adapter（upstream 阶段）</b>，CPR 暂不会把任何流量路由到 SIWC。点击右侧「补全绑定并同步」即可自动添加 OpenAI 上游适配器绑定并热生效。
      </span>
      <ZButton class="notice-action" size="small" type="primary" :loading="pending === 'sync-adapter'" :disabled="!!pending" @click="syncAdapterNow">
        补全绑定并同步
      </ZButton>
    </div>

    <div v-if="notice" class="notice tone-success" role="status">
      <CheckCircle2 :size="16" />
      <span>{{ notice }}</span>
      <button type="button" class="notice-close" aria-label="关闭提示" @click="notice = ''">×</button>
    </div>

    <div v-if="error" class="notice tone-danger" role="alert">
      <CircleAlert :size="16" />
      <span>{{ error }}</span>
      <button type="button" class="notice-close" aria-label="关闭错误" @click="error = ''">×</button>
    </div>

    <section v-if="data" class="kpi-grid">
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">
        <span class="kpi-label">OpenAI OAuth 账号</span>
        <strong class="kpi-val">{{ data.summary.totalOAuth }}</strong>
        <span class="kpi-sub">可挂载双授权的目标池</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'bound' }" @click="filterMode = 'bound'">
        <span class="kpi-label">已绑定 SIWC</span>
        <strong class="kpi-val">{{ data.summary.bound }}</strong>
        <span class="kpi-sub">AES-256-GCM 独立加密槽</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'enabled' }" @click="filterMode = 'enabled'">
        <span class="kpi-label">已启用 SIWC 通道</span>
        <strong class="kpi-val tone-teal">{{ data.summary.enabled }}</strong>
        <span class="kpi-sub">推理走 api.openai.com/v1</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'verified' }" @click="filterMode = 'verified'">
        <span class="kpi-label">资格验证通过</span>
        <strong class="kpi-val tone-green">{{ data.summary.verified }}</strong>
        <span class="kpi-sub">已确认非 403 可用</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'ineligible' }" @click="filterMode = 'ineligible'">
        <span class="kpi-label">403 资格不可用</span>
        <strong class="kpi-val tone-red">{{ data.summary.ineligible }}</strong>
        <span class="kpi-sub">自动保留 OA 凭据</span>
      </button>
    </section>

    <section class="card-panel">
      <div class="toolbar">
        <div class="toolbar-filters">
          <div class="search-box">
            <ZInput v-model="keyword" placeholder="搜索邮箱、名称、套餐、分组或代理…" clearable aria-label="搜索账号" />
          </div>
          <ZSelect v-model="groupFilter" class="filter-select" :options="groupOptions" aria-label="按分组筛选" />
          <ZSelect v-model="planFilter" class="filter-select" :options="planOptions" aria-label="按订阅筛选" />
          <ZSelect v-model="sortMode" class="filter-select filter-sort" :options="sortOptions" aria-label="排序方式" />
        </div>
        <div class="toolbar-sub">
          <div class="filter-pills" role="tablist" aria-label="按绑定状态筛选">
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">全部</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'enabled' }" @click="filterMode = 'enabled'">已启用 SIWC</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'verified' }" @click="filterMode = 'verified'">已通过验证</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'bound' }" @click="filterMode = 'bound'">已绑定</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'unbound' }" @click="filterMode = 'unbound'">未绑定</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'ineligible' }" @click="filterMode = 'ineligible'">403 异常</button>
          </div>
          <span v-if="data" class="ver-tag">匹配 {{ filteredRows.length }} / {{ data.items.length }} 个</span>
        </div>
      </div>

      <div class="table-wrap">
        <table v-if="filteredRows.length" class="siwc-table">
          <thead>
            <tr>
              <th>OpenAI OAuth 账号</th>
              <th>订阅 / 额度</th>
              <th>分组 / 状态 / 代理</th>
              <th>SIWC 资格与令牌</th>
              <th>推理通道（双授权开关）</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in filteredRows" :key="row.account.id">
              <td class="col-acct">
                <div class="identity">
                  <span class="avatar" aria-hidden="true">{{ accountInitial(row.account) }}</span>
                  <div class="identity-text">
                    <b :title="row.account.email || row.account.name || row.account.id">
                      {{ row.account.email || row.account.name || row.account.id }}
                    </b>
                    <small
                      v-if="row.account.name && row.account.name !== row.account.email"
                      :title="row.account.name"
                    >
                      {{ row.account.name }}
                    </small>
                  </div>
                </div>
              </td>
              <td class="col-plan">
                <div class="plan-cell">
                  <div class="plan-head">
                    <span
                      class="pill plan-pill"
                      :class="planTierClass(row.account.planType)"
                      :style="planStyle(row.account.planType)"
                      :title="row.account.planType ? `${planDisplayName(row.account.planType)} (${row.account.planType})` : undefined"
                    >
                      {{ planDisplayName(row.account.planType) }}
                    </span>
                    <span v-if="row.account.weight != null && row.account.weight !== 100" class="weight-mini">
                      权 {{ row.account.weight }}
                    </span>
                  </div>
                  <div v-if="row.account.quota5hUsed != null || row.account.quota7dUsed != null" class="quota-bars tabular">
                    <div
                      v-if="row.account.quota5hUsed != null"
                      class="q-row"
                      :title="`5h 已用 ${Math.round(row.account.quota5hUsed)}%${row.account.quota5hLimitPercent != null ? ' · 调度上限 ' + row.account.quota5hLimitPercent + '%' : ''}`"
                    >
                      <span>5h</span>
                      <span class="q-track">
                        <i :class="`tone-${quotaTone(row.account.quota5hUsed)}`" :style="{ width: `${Math.min(100, Math.max(0, row.account.quota5hUsed))}%` }" />
                        <em v-if="row.account.quota5hLimitPercent != null && row.account.quota5hLimitPercent < 100" class="q-cap-mark" :style="{ left: `${row.account.quota5hLimitPercent}%` }" />
                      </span>
                      <b>{{ Math.round(row.account.quota5hUsed) }}%</b>
                      <small v-if="row.account.quota5hLimitPercent != null" class="q-lim" :class="{ hit: row.account.quota5hUsed >= row.account.quota5hLimitPercent }">限{{ row.account.quota5hLimitPercent }}%</small>
                      <small v-if="row.account.quota5hResetAt" class="q-reset">{{ formatResetShort(row.account.quota5hResetAt, nowMs) }}</small>
                    </div>
                    <div
                      v-if="row.account.quota7dUsed != null"
                      class="q-row"
                      :title="`7d 已用 ${Math.round(row.account.quota7dUsed)}%${row.account.quota7dLimitPercent != null ? ' · 调度上限 ' + row.account.quota7dLimitPercent + '%' : ''}`"
                    >
                      <span>7d</span>
                      <span class="q-track">
                        <i :class="`tone-${quotaTone(row.account.quota7dUsed)}`" :style="{ width: `${Math.min(100, Math.max(0, row.account.quota7dUsed))}%` }" />
                        <em v-if="row.account.quota7dLimitPercent != null && row.account.quota7dLimitPercent < 100" class="q-cap-mark" :style="{ left: `${row.account.quota7dLimitPercent}%` }" />
                      </span>
                      <b>{{ Math.round(row.account.quota7dUsed) }}%</b>
                      <small v-if="row.account.quota7dLimitPercent != null" class="q-lim" :class="{ hit: row.account.quota7dUsed >= row.account.quota7dLimitPercent }">限{{ row.account.quota7dLimitPercent }}%</small>
                      <small v-if="row.account.quota7dResetAt" class="q-reset">{{ formatResetShort(row.account.quota7dResetAt, nowMs) }}</small>
                    </div>
                  </div>
                </div>
              </td>
              <td class="col-group">
                <div class="group-stack">
                  <div class="pill-row">
                    <template v-if="row.account.groups.length">
                      <span
                        v-for="g in row.account.groups.slice(0, 2)"
                        :key="g"
                        class="group-pill"
                        :class="groupPillTone(g)"
                        :title="g"
                      >
                        <span class="group-pill-text">{{ g }}</span>
                      </span>
                      <span
                        v-if="row.account.groups.length > 2"
                        class="group-pill is-more"
                        :title="row.account.groups.join('、')"
                      >
                        +{{ row.account.groups.length - 2 }}
                      </span>
                    </template>
                    <span v-else class="group-pill is-empty">未分组</span>
                  </div>
                  <div class="pill-row">
                    <span class="pill dot sm" :class="accountStatusInfo(row.account).tone">
                      {{ accountStatusInfo(row.account).text }}
                    </span>
                    <span
                      class="proxy-chip"
                      :class="row.account.outboundProxyName ? 'is-proxy' : 'is-direct'"
                      :title="row.account.outboundProxyName || '直连出口'"
                    >
                      <template v-if="countryFlag(row.account.proxyCountry)">{{ countryFlag(row.account.proxyCountry) }} </template>
                      <template v-if="row.account.proxyCountry">{{ row.account.proxyCountry }} · </template>
                      {{ row.account.outboundProxyName || '直连' }}
                    </span>
                  </div>
                </div>
              </td>
              <td>
                <div class="pill-row">
                  <span class="tag-chip" :class="eligibilityLabel(row).tone">{{ eligibilityLabel(row).text }}</span>
                  <span v-if="row.siwc" class="tag-chip mono" :title="`client_id: ${row.siwc.clientIdPrefix}…`">{{ row.siwc.agentName }}</span>
                </div>
                <div v-if="row.siwc" class="meta-sub">
                  {{ formatRemaining(row.siwc.expiresAtMs) }}
                  <template v-if="row.siwc.checkedAtMs"> · 验于 {{ formatTime(row.siwc.checkedAtMs) }}</template>
                </div>
                <div v-if="row.siwc?.eligibilityError" class="err-hint">{{ row.siwc.eligibilityError }}</div>
                <div v-else-if="row.siwc?.lastRefreshError" class="err-hint">刷新报错：{{ row.siwc.lastRefreshError }}</div>
              </td>
              <td>
                <div class="channel-cell">
                  <ZSwitch
                    :model-value="!!(row.siwc?.enabled && row.siwc.eligibility !== 'ineligible')"
                    :disabled="!row.siwc || row.siwc.eligibility !== 'verified' || !!pending"
                    :aria-label="`切换 ${row.account.email || row.account.name} 的 SIWC 推理通道`"
                    @update:model-value="toggleAccount(row, Boolean($event))"
                  />
                  <span class="channel-label" :class="{ 'is-siwc': row.siwc?.enabled && row.siwc.eligibility !== 'ineligible' }">
                    {{ row.siwc?.enabled && row.siwc.eligibility !== 'ineligible' ? 'SIWC 推理中' : '原生 Codex OA' }}
                  </span>
                </div>
              </td>
              <td>
                <div class="row-actions">
                  <ZButton size="small" :disabled="!!pending" @click="openAuthModal(row, false)">
                    <template #icon><KeyRound :size="13" /></template>
                    {{ row.siwc ? '重授权' : '绑定 SIWC' }}
                  </ZButton>
                  <ZButton
                    v-if="row.siwc"
                    size="small"
                    type="primary"
                    :loading="pending === `verify:${row.account.id}`"
                    :disabled="!!pending"
                    @click="verifyAccount(row)"
                  >
                    <template #icon><ShieldCheck :size="13" /></template>
                    验证资格
                  </ZButton>
                  <ZButton
                    v-if="row.siwc"
                    size="small"
                    :loading="pending === `refresh:${row.account.id}`"
                    :disabled="!!pending"
                    @click="refreshAccount(row)"
                  >
                    刷令牌
                  </ZButton>
                  <ZButton
                    v-if="row.siwc"
                    size="small"
                    type="danger"
                    :disabled="!!pending"
                    title="解绑 SIWC（不删除 CPR 原生 OA 账号）"
                    @click="openUnbind(row)"
                  >
                    <template #icon><Trash2 :size="13" /></template>
                  </ZButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
        <div v-else class="empty-box">
          {{ loading ? '正在读取 CPR OpenAI OAuth 账号…' : '没有匹配的 OpenAI OAuth 账号。' }}
        </div>
      </div>
    </section>

    <!-- Bind / Reauth Modal -->
    <ViewportDialog v-model="authOpen" :title="authRow?.siwc ? '重新授权 SIWC 双授权凭据' : '绑定 SIWC 双授权凭据'" width="38rem">
      <div v-if="authRow" class="dlg-body">
        <p class="dlg-help">
          目标账号：<b>{{ authRow.account.email || authRow.account.name }}</b>
          <span
            v-if="authRow.account.planType"
            class="pill sm plan-pill inline-pill"
            :class="planTierClass(authRow.account.planType)"
            :style="planStyle(authRow.account.planType)"
          >{{ planDisplayName(authRow.account.planType) }}</span>
          （出口代理：{{ authRow.account.outboundProxyName || '直连' }}）。
          绑定过程绝不修改 CPR 原生 Codex OAuth 令牌。
        </p>

        <div class="step-box">
          <div class="step-title">
            <span>第 1 步：生成 OpenAI SIWC 授权链接</span>
            <ZButton
              v-if="authRow.siwc"
              size="small"
              :disabled="!!pending"
              @click="authForceNew = !authForceNew; authSession = null"
            >
              {{ authForceNew ? '改回复用原 client_id' : '强制重新注册新 client_id' }}
            </ZButton>
          </div>
          <div v-if="!authRow.siwc || authForceNew" class="dlg-field">
            <label class="dlg-label">应用标识（agent_name_hint）</label>
            <ZInput v-model="authAgentName" placeholder="如：CPR-SIWC" maxlength="64" />
          </div>
          <div>
            <ZButton type="primary" :loading="pending === 'begin-auth'" :disabled="!!pending" @click="generateAuthUrl">
              {{ authSession ? '重新生成授权链接' : '生成授权链接' }}
            </ZButton>
          </div>
          <template v-if="authSession">
            <div class="url-box" title="点击一键全选链接" @click="selectElementText">{{ authSession.authorizeUrl }}</div>
            <div class="pill-row">
              <ZButton size="small" @click="copyAuthorizeUrl">
                <template #icon><Copy :size="13" /></template>
                {{ copiedUrl ? '已复制' : '复制链接' }}
              </ZButton>
              <ZButton size="small" @click="openAuthorizeTab">
                <template #icon><ExternalLink :size="13" /></template>
                新窗口打开登录
              </ZButton>
              <span class="ver-tag">{{ authSession.isReauth ? '复用原 client_id + id_token_hint' : '首次动态注册' }}</span>
            </div>
          </template>
        </div>

        <div v-if="authSession" class="step-box">
          <div class="step-title"><span>第 2 步：粘贴浏览器回跳的完整回调 URL</span></div>
          <p class="dlg-help">在浏览器完成 ChatGPT 授权后，页面会跳转到 <span class="mono">http://127.0.0.1:1455/auth/callback?code=...&amp;state=...&amp;client_id=...</span>（打不开属正常），直接复制地址栏完整 URL 粘贴到下方：</p>
          <textarea
            v-model="authCallbackUrl"
            class="cb-textarea"
            placeholder="http://127.0.0.1:1455/auth/callback?code=...&state=...&client_id=..."
            aria-label="SIWC 回调 URL"
          />
          <label class="auto-check-row">
            <ZCheckbox v-model="authAutoVerifyAndEnable" label="保存后自动验证资格，验证通过后自动开启 SIWC 推理通道" />
          </label>
        </div>
      </div>
      <template #footer>
        <div class="dlg-footer-stack">
          <div v-if="authError" class="notice tone-danger" role="alert">
            <CircleAlert :size="15" />
            <span>{{ authError }}</span>
          </div>
          <div class="dlg-footer-btns">
            <ZButton :disabled="!!pending" @click="authOpen = false">取消</ZButton>
            <ZButton
              type="primary"
              :loading="pending === 'complete-auth'"
              :disabled="!authSession || !authCallbackUrl.trim() || !!pending"
              @click="submitCallback"
            >
              {{ authAutoVerifyAndEnable ? '兑换、验证并开启' : '兑换并加密保存' }}
            </ZButton>
          </div>
        </div>
      </template>
    </ViewportDialog>

    <!-- Settings Modal -->
    <ViewportDialog v-model="settingsOpen" title="SIWC 插件设置" width="34rem">
      <div class="dlg-body">
        <div class="dlg-field">
          <label class="dlg-label">默认应用标识（agent_name_hint）</label>
          <ZInput v-model="settingsDraft.defaultAgentName" placeholder="CPR-SIWC" maxlength="64" />
        </div>
        <div class="dlg-field">
          <label class="dlg-label">资格验证测试模型</label>
          <ZInput v-model="settingsDraft.verifyModel" placeholder="gpt-5.4-mini" maxlength="128" />
          <p class="dlg-help">点击「验证资格」时向 <span class="mono">https://api.openai.com/v1/responses</span> 发送极简请求验证该号是否非 403。</p>
        </div>
        <div class="dlg-field">
          <label class="dlg-label">令牌提前刷新余量（秒）</label>
          <ZInput v-model="settingsRefreshInput" type="number" min="60" max="3600" placeholder="600" />
          <p class="dlg-help">访问令牌距过期不足该时长时自动单飞刷新（范围 60–3600 秒，严格遵守 OpenAI earliest_refresh_at）。</p>
        </div>
        <div class="switch-row">
          <div class="switch-row-text">
            <b>切换通道时自动同步适配器</b>
            <span>开启/关闭某号 SIWC 开关后自动递增 syncNonce 触发 CPR 热更新接管账号列表。</span>
          </div>
          <ZSwitch v-model="settingsDraft.autoSyncAdapter" />
        </div>
      </div>
      <template #footer>
        <div class="dlg-footer-stack">
          <div v-if="settingsError" class="notice tone-danger" role="alert">
            <CircleAlert :size="15" />
            <span>{{ settingsError }}</span>
          </div>
          <div class="dlg-footer-btns">
            <ZButton :disabled="!!pending" @click="settingsOpen = false">取消</ZButton>
            <ZButton type="primary" :loading="pending === 'save-settings'" :disabled="!!pending" @click="submitSettings">保存设置</ZButton>
          </div>
        </div>
      </template>
    </ViewportDialog>

    <!-- Unbind Confirm Modal -->
    <ViewportDialog v-model="unbindOpen" title="确认解绑 SIWC 凭据" width="30rem">
      <div v-if="unbindTarget" class="dlg-body">
        <p class="dlg-help">
          确定解绑 <b>{{ unbindTarget.account.email || unbindTarget.account.name }}</b> 的 SIWC 凭据？
          解绑后该账号将自动切回 CPR 原生 Codex OAuth 通道，不会影响原账号的分组、权重、额度或生命周期记录。
        </p>
      </div>
      <template #footer>
        <div class="dlg-footer-stack">
          <div v-if="unbindError" class="notice tone-danger" role="alert">
            <CircleAlert :size="15" />
            <span>{{ unbindError }}</span>
          </div>
          <div class="dlg-footer-btns">
            <ZButton :disabled="!!pending" @click="unbindOpen = false">取消</ZButton>
            <ZButton type="danger" :loading="pending.startsWith('unbind:')" :disabled="!!pending" @click="confirmUnbind">确认解绑</ZButton>
          </div>
        </div>
      </template>
    </ViewportDialog>
  </main>
</template>
