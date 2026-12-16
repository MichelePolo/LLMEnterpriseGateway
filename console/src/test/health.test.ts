import i18next from 'i18next'
import { beforeAll, describe, expect, it } from 'vitest'

import it_ from '@/i18n/locales/it.json'
import { failureLabel, healthSummary } from '@/pages/providers/health'

const i18n = i18next.createInstance()
beforeAll(async () => {
  await i18n.init({ lng: 'it', resources: { it: { translation: it_ } } })
})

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
})
