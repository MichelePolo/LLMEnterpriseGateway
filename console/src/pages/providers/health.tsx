import type { TFunction } from 'i18next'
import { useTranslation } from 'react-i18next'

import type { Provider } from '@/api/queries'
import { StatusBadge } from '@/components/app/status-badge'
import { useFormat } from '@/lib/format'
import { HEALTH_TONE } from '@/lib/providers'

type Health = Provider['health']

/** Failure categories with their own label; any other is shown as it comes. */
const FAILURES = ['provider_error', 'provider_overloaded', 'timeout', 'authentication', 'permission', 'not_found'] as const
type Failure = (typeof FAILURES)[number]

function isFailure(category: string): category is Failure {
  return (FAILURES as readonly string[]).includes(category)
}

/**
 * The numbers behind a provider's state (ADR-0028), in the console language: `long` for
 * the provider page, `short` under the badge in the list (empty without attempts).
 */
// oxlint-disable-next-line react/only-export-components
export function healthSummary(t: TFunction, h: Health): { long: string; short: string } {
  const minutes = Math.round((h.window_seconds ?? 900) / 60)
  const attempts = h.attempts ?? 0
  if (attempts === 0) return { long: t('providers.health.none', { minutes }), short: '' }
  const parts: string[] = []
  if (h.failures) parts.push(t('providers.health.failures', { count: h.failures }))
  if (h.limited) parts.push(t('providers.health.limited', { count: h.limited }))
  const head = t('providers.health.attempts', { count: attempts, minutes })
  return {
    long: parts.length ? `${head}: ${parts.join(', ')}` : head,
    short: [t('providers.health.attemptsShort', { count: attempts }), ...parts].join(' · '),
  }
}

/** Label of a canonical error category that counts as a failure. */
// oxlint-disable-next-line react/only-export-components
export function failureLabel(t: TFunction, category: string): string {
  return isFailure(category) ? t(`providers.health.category.${category}`) : category
}

/** Badge of a provider: its state when enabled. */
export function HealthBadge({ provider }: { provider: Provider }) {
  const { t } = useTranslation()
  if (!provider.enabled) return <StatusBadge tone="neutral">{t('common.disabled')}</StatusBadge>
  const s = provider.health.status
  return <StatusBadge tone={HEALTH_TONE[s]}>{t(`status.${s}`)}</StatusBadge>
}

/** Badge with the short numbers under it, for the provider list. */
export function HealthCell({ provider }: { provider: Provider }) {
  const { t } = useTranslation()
  const { short } = healthSummary(t, provider.health)
  return (
    <div className="flex flex-col items-start gap-1">
      <HealthBadge provider={provider} />
      {provider.enabled && short && <span className="text-muted-foreground text-xs">{short}</span>}
    </div>
  )
}

/** State, numbers, last failure and last success, for the provider page. */
export function HealthDetails({ provider }: { provider: Provider }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const h = provider.health
  return (
    <div className="flex flex-col items-start gap-1">
      <HealthBadge provider={provider} />
      {provider.enabled && (
        <>
          <span>{healthSummary(t, h).long}</span>
          {h.last_failure_category && (
            <span className="text-muted-foreground">
              {t('providers.health.lastFailure', { category: failureLabel(t, h.last_failure_category) })}
            </span>
          )}
          {h.last_success_at && (
            <span className="text-muted-foreground">
              {t('providers.health.lastSuccess', { when: fmt.relative(h.last_success_at) })}
            </span>
          )}
          <span className="text-muted-foreground text-xs">{t('providers.health.hint')}</span>
        </>
      )}
    </div>
  )
}
