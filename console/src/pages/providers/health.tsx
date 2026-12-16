import type { TFunction } from 'i18next'
import { useTranslation } from 'react-i18next'

import type { Provider } from '@/api/queries'
import { StatusBadge } from '@/components/app/status-badge'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { useFormat } from '@/lib/format'
import { HEALTH_TONE } from '@/lib/providers'
import { cn } from '@/lib/utils'

type Health = Provider['health']
type Bucket = NonNullable<Health['history']>['buckets'][number]
type Counts = { attempts?: number; failures?: number; limited?: number }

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
  const parts = troubles(t, h)
  const head = t('providers.health.attempts', { count: attempts, minutes })
  return {
    long: parts.length ? `${head}: ${parts.join(', ')}` : head,
    short: [t('providers.health.attemptsShort', { count: attempts }), ...parts].join(' · '),
  }
}

/** Failures and limits, only those that are not zero. */
function troubles(t: TFunction, n: Counts): string[] {
  const parts: string[] = []
  if (n.failures) parts.push(t('providers.health.failures', { count: n.failures }))
  if (n.limited) parts.push(t('providers.health.limited', { count: n.limited }))
  return parts
}

const STATES = ['healthy', 'degraded', 'down', 'unknown'] as const

/** What the uptime bar says to a screen reader: how many hours in each state. */
// oxlint-disable-next-line react/only-export-components
export function historySummary(t: TFunction, buckets: Bucket[], hours: number): string {
  const parts = STATES.map((s) => [s, buckets.filter((b) => b.status === s).length] as const)
    .filter(([, n]) => n > 0)
    .map(([s, n]) => t(`providers.health.history.${s}`, { count: n }))
  return `${t('providers.health.history.title', { hours })}: ${parts.join(', ')}`
}

/** Tooltip of one block of the bar: its hours, its state and its numbers. */
// oxlint-disable-next-line react/only-export-components
export function bucketLabel(t: TFunction, b: Bucket, range: string): string {
  const numbers = b.attempts
    ? [t('providers.health.attemptsShort', { count: b.attempts }), ...troubles(t, b)].join(' · ')
    : t('providers.health.history.noAttempts')
  return `${range} · ${t(`status.${b.status}`)} · ${numbers}`
}

/**
 * Colors of the blocks, from the semantic palette only. An hour without calls has seen no
 * error either: gray inside, green border, so that a quiet provider does not look broken.
 */
const BLOCK: Record<Bucket['status'], string> = {
  healthy: 'bg-success',
  degraded: 'bg-warning',
  down: 'bg-destructive',
  unknown: 'bg-muted-foreground/45 border border-success',
}

/** One block per hour of the last day, oldest on the left, each with its tooltip. */
export function UptimeBar({ health, labels = false }: { health: Health; labels?: boolean }) {
  const { t } = useTranslation()
  const fmt = useFormat()
  const history = health.history
  if (!history?.buckets.length) return null
  const { buckets, bucket_seconds } = history
  const hours = Math.round((buckets.length * bucket_seconds) / 3600)
  const end = (b: Bucket) => new Date(new Date(b.start).getTime() + bucket_seconds * 1000).toISOString()
  return (
    <div className="flex w-fit flex-col gap-0.5">
      <div role="img" aria-label={historySummary(t, buckets, hours)} className="flex h-4 gap-px">
        {buckets.map((b, i) => {
          const until = i === buckets.length - 1 ? t('providers.health.history.now') : fmt.time(end(b))
          return (
            <Tooltip key={b.start}>
              <TooltipTrigger asChild>
                <span data-status={b.status} className={cn('w-1.5 rounded-[2px]', BLOCK[b.status])} />
              </TooltipTrigger>
              <TooltipContent>{bucketLabel(t, b, `${fmt.time(b.start)}–${until}`)}</TooltipContent>
            </Tooltip>
          )
        })}
      </div>
      {labels && (
        <div aria-hidden className="text-muted-foreground flex justify-between text-xs">
          <span>{t('providers.health.history.start', { hours })}</span>
          <span>{t('providers.health.history.now')}</span>
        </div>
      )}
    </div>
  )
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

/** Badge, the short numbers of the window and the uptime bar, for the provider list. */
export function HealthCell({ provider }: { provider: Provider }) {
  const { t } = useTranslation()
  const { short } = healthSummary(t, provider.health)
  return (
    <div className="flex flex-col items-start gap-1">
      <HealthBadge provider={provider} />
      {provider.enabled && short && <span className="text-muted-foreground text-xs">{short}</span>}
      {provider.enabled && <UptimeBar health={provider.health} />}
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
          <UptimeBar health={h} labels />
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
