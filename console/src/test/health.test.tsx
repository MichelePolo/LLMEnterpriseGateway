import { render, screen } from '@testing-library/react'
import i18next from 'i18next'
import { beforeAll, describe, expect, it } from 'vitest'

import type { Schemas } from '@/api/client'
import appI18n from '@/i18n'
import it_ from '@/i18n/locales/it.json'
import { TooltipProvider } from '@/components/ui/tooltip'
import { bucketLabel, failureLabel, healthSummary, historySummary, UptimeBar } from '@/pages/providers/health'

const i18n = i18next.createInstance()
beforeAll(async () => {
  await i18n.init({ lng: 'it', resources: { it: { translation: it_ } } })
  await appI18n.changeLanguage('it')
})

/** 24 hourly buckets from 2027-01-14 09:00 UTC, unknown unless `states` says otherwise. */
function history(states: Partial<Record<number, 'healthy' | 'degraded' | 'down'>> = {}) {
  const start = Date.parse('2027-01-14T09:00:00Z')
  return {
    bucket_seconds: 3600,
    buckets: Array.from({ length: 24 }, (_, i): Schemas['ProviderHealthBucket'] => {
      const status = states[i] ?? 'unknown'
      const attempts = status === 'unknown' ? 0 : 4
      const failures = status === 'down' ? 4 : status === 'degraded' ? 1 : 0
      return { start: new Date(start + i * 3600_000).toISOString(), status, attempts, failures, limited: 0 }
    }),
  }
}

describe('provider health', () => {
  it('says there was no traffic, with nothing under the badge', () => {
    expect(healthSummary(i18n.t, { status: 'unknown', window_seconds: 900, attempts: 0 })).toEqual({
      long: 'Nessun tentativo negli ultimi 15 minuti',
      short: '',
    })
  })

  it('names only the numbers that are not zero', () => {
    expect(healthSummary(i18n.t, { status: 'healthy', window_seconds: 900, attempts: 1, failures: 0, limited: 0 })).toEqual({
      long: '1 tentativo negli ultimi 15 minuti',
      short: '1 tentativo',
    })
    expect(healthSummary(i18n.t, { status: 'degraded', window_seconds: 900, attempts: 12, failures: 3, limited: 1 })).toEqual({
      long: '12 tentativi negli ultimi 15 minuti: 3 falliti, 1 frenato dal provider',
      short: '12 tentativi · 3 falliti · 1 frenato dal provider',
    })
  })

  it('labels the failure categories and leaves unknown ones as they come', () => {
    expect(failureLabel(i18n.t, 'timeout')).toBe('timeout o connessione non riuscita')
    expect(failureLabel(i18n.t, 'from_a_newer_node')).toBe('from_a_newer_node')
  })

  it('tells a screen reader how many hours were in each state', () => {
    const h = history({ 20: 'healthy', 21: 'down', 22: 'degraded', 23: 'healthy' })
    expect(historySummary(i18n.t, h.buckets, 24)).toBe(
      'Ultime 24 ore, un blocco per ora: 2 ore operative, 1 ora degradata, 1 ora non raggiungibile, 20 ore senza traffico',
    )
  })

  it('labels a block with its hours, its state and its numbers', () => {
    const [empty, down] = [history().buckets[0], history({ 1: 'down' }).buckets[1]]
    expect(bucketLabel(i18n.t, empty, '10:00–11:00')).toBe('10:00–11:00 · Sconosciuto · nessun tentativo')
    expect(bucketLabel(i18n.t, down, '11:00–12:00')).toBe('11:00–12:00 · Non raggiungibile · 4 tentativi · 4 falliti')
  })

  it('draws one block per hour, colored by the semantic palette', () => {
    const { container } = render(
      <TooltipProvider>
        <UptimeBar health={{ status: 'down', history: history({ 22: 'healthy', 23: 'down' }) }} labels />
      </TooltipProvider>,
    )
    const blocks = container.querySelectorAll('[data-status]')
    expect(blocks).toHaveLength(24)
    expect(blocks[23].className).toContain('bg-destructive')
    expect(blocks[22].className).toContain('bg-success')
    expect(blocks[0].className).toContain('bg-muted-foreground/45')
    expect(blocks[0].className).toContain('border-success')
    expect(screen.getByRole('img').getAttribute('aria-label')).toMatch(/^Ultime 24 ore/)
    expect(screen.getByText('adesso')).toBeTruthy()
  })
})

