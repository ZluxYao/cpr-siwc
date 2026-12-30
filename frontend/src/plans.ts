// CPR OpenAI plan aliases, display names, and tiered prestige badge styling (aligned with cpr-sentinel).
const aliases = new Map([
  ['team', 'business'], ['self_serve_business_usage_based', 'business'],
  ['self_serve_business_prolite', 'business premium'],
  ['business', 'enterprise'], ['ent26', 'enterprise'], ['hc', 'enterprise'],
  ['enterprise_cbp_usage_based', 'enterprise'], ['enterprise_cbp_automation', 'enterprise (automation)'],
  ['education', 'edu'], ['edu_plus', 'edu plus'], ['edu_pro', 'edu pro'],
  ['sci', 'academic researchers'], ['sci_plus', 'academic researchers plus'],
])

export type PlanTierKey = 'pro500' | 'pro200' | 'pro100' | 'team5x' | 'plus' | 'team' | 'go' | 'free' | ''

export function normalizePlanTier(plan: string | null | undefined): PlanTierKey {
  const raw = (plan || '').trim().toLowerCase().replace(/[\s_-]+/g, '')
  if (!raw || raw === 'unknown') return ''
  if (raw.includes('business') || raw.includes('team')) {
    if (raw.includes('prolite') || raw.includes('premium') || raw.includes('5x') || raw.includes('pro')) {
      return 'team5x'
    }
    return 'team'
  }
  if (raw.includes('500') || raw.includes('promax')) return 'pro500'
  if (raw.includes('100') || raw.includes('prolite')) return 'pro100'
  if (raw.includes('200') || raw === 'chatgptpro' || raw === 'pro' || raw.includes('pro')) return 'pro200'
  if (raw.includes('plus')) return 'plus'
  if (raw.includes('enterprise') || raw === 'ent26' || raw === 'hc') return 'team'
  if (raw === 'go' || raw.includes('chatgptgo')) return 'go'
  if (raw.includes('free') || raw === 'basic') return 'free'
  return ''
}

export function planLabel(plan: string | null | undefined) {
  const key = plan?.trim().toLowerCase() || ''
  return aliases.get(key) ?? key
}

export function planDisplayName(plan: string | null | undefined): string {
  const tier = normalizePlanTier(plan)
  if (tier === 'pro500') return 'Pro 500'
  if (tier === 'pro200') return 'Pro 200'
  if (tier === 'pro100') return 'Pro 100'
  if (tier === 'team5x') return 'Team 5x'
  const raw = (plan || '').trim()
  if (!raw || raw.toLowerCase() === 'unknown') return '未知'
  const lower = raw.toLowerCase()
  if (tier === 'team') {
    if (lower.includes('enterprise') || lower === 'ent26' || lower === 'hc') {
      return aliases.get(lower) ?? raw
    }
    return 'Team 1x'
  }
  if (tier === 'plus') return 'Plus'
  if (tier === 'go') return 'Go'
  if (tier === 'free') return 'Free'
  return raw
}

export function planTierClass(plan: string | null | undefined): string {
  const tier = normalizePlanTier(plan)
  if (tier === 'pro500' || tier === 'pro200' || tier === 'pro100' || tier === 'team5x' || tier === 'team' || tier === 'plus') {
    return `plan-tier-${tier}`
  }
  return ''
}

export function planSortRank(plan: string | null | undefined): string {
  const tier = normalizePlanTier(plan)
  if (tier === 'pro500') return '01-pro500'
  if (tier === 'pro200') return '02-pro200'
  if (tier === 'pro100') return '03-pro100'
  if (tier === 'team5x') return '04-team5x'
  if (tier === 'plus') return '05-plus'
  if (tier === 'team') return '06-team'
  if (tier === 'go') return '07-go'
  if (tier === 'free') return '08-free'
  const label = planLabel(plan)
  return `99-${label || 'unknown'}`
}

const fallback = ['blue', 'green', 'cyan', 'orange']
export function planStyle(plan: string | null | undefined) {
  if (planTierClass(plan)) return undefined
  const label = planLabel(plan)
  if (!label || label === 'unknown') return undefined
  let color: string
  switch (label) {
    case 'free': case 'go': case 'api': case 'academic researchers': case 'academic researchers plus':
      color = 'cyan'; break
    case 'plus': case 'enterprise': case 'enterprise (automation)':
      color = 'blue'; break
    case 'team': case 'business': case 'business premium':
      color = 'orange'; break
    case 'edu': case 'edu plus': case 'edu pro':
      color = 'green'; break
    default: {
      let hash = 0
      for (const c of label) hash += c.codePointAt(0)!
      color = fallback[hash % fallback.length]
    }
  }
  const base = `var(--z-color-${color}-container)`
  const strong = `var(--z-color-${color}-container-strong)`
  return {
    color: `var(--z-color-${color}-on-container)`,
    backgroundColor: label === 'plus' ? base : strong,
  }
}
