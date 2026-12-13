import i18next from 'i18next'
import { beforeAll, describe, expect, it } from 'vitest'

import it_ from '@/i18n/locales/it.json'
import { limitsSummary, spentPercent, windowLabel } from '@/pages/limits/limits'

const i18n = i18next.createInstance()
beforeAll(async () => {
  await i18n.init({ lng: 'it', resources: { it: { translation: it_ } } })
})

describe('limits', () => {
  it('summarizes budget and rate limits in one line each', () => {
    const lines = limitsSummary(i18n.t, {
      budget: { amount: { amount: '500', currency: 'EUR' }, period: 'month', on_exhausted: 'alert_only' },
      rate_limits: [
        { metric: 'requests', limit: 60, window_seconds: 60 },
        { metric: 'concurrent_requests', limit: 4, window_seconds: 1 },
        { metric: 'total_tokens', limit: 100000, window_seconds: 90 },
      ],
    })
    expect(lines).toEqual([
      '500 EUR al mese (solo avviso)',
      '60 richieste al minuto',
      '4 richieste contemporanee',
      '100000 token totali ogni 90 secondi',
    ])
    expect(limitsSummary(i18n.t, undefined)).toEqual([])
  })

  it('labels windows', () => {
    expect(windowLabel(i18n.t, 3600)).toBe("all'ora")
    expect(windowLabel(i18n.t, 1)).toBe('al secondo')
  })

  it('computes the spent share within bounds', () => {
    expect(spentPercent('25', '100')).toBe(25)
    expect(spentPercent('150', '100')).toBe(100)
    expect(spentPercent('0', '0')).toBe(0)
    expect(spentPercent('0.01', '0')).toBe(100)
  })
})
