import i18next from 'i18next'
import { beforeAll, describe, expect, it } from 'vitest'

import it_ from '@/i18n/locales/it.json'
import { effectiveLoggingSummary, loggingPolicySummary } from '@/pages/limits/logging'
import { bodyNotes, bodyText, sizeLabel } from '@/pages/payloads'

const i18n = i18next.createInstance()
beforeAll(async () => {
  await i18n.init({ lng: 'it', resources: { it: { translation: it_ } } })
})

describe('logging policy', () => {
  it('summarizes what a level sets, and only that', () => {
    expect(loggingPolicySummary(i18n.t, {})).toBe('')
    expect(loggingPolicySummary(i18n.t, undefined)).toBe('')
    expect(loggingPolicySummary(i18n.t, { mode: 'sampled', sample_percent: 20, retention_days: 1, locked: ['redaction'] })).toBe(
      'Campionato 20% · 1 giorno · bloccati: Redazione',
    )
    expect(loggingPolicySummary(i18n.t, { retention_days: 7, redaction: false })).toBe('7 giorni · redazione spenta')
  })

  it('summarizes the resolved policy of a key', () => {
    expect(effectiveLoggingSummary(i18n.t, { mode: 'metadata_only', sample_percent: 0, retention_days: 30, redaction: true })).toBe('Solo metadati')
    expect(effectiveLoggingSummary(i18n.t, { mode: 'sampled', sample_percent: 5, retention_days: 30, redaction: true })).toBe(
      'Campionato 5% · 30 giorni · redazione attiva',
    )
  })
})

describe('payloads', () => {
  it('formats sizes and bodies', () => {
    expect(sizeLabel(512)).toBe('512 B')
    expect(sizeLabel(1536)).toBe('1,5 KB')
    expect(bodyText({ encoding: 'json', content: { a: 1 }, size_bytes: 7, truncated: false })).toBe('{\n  "a": 1\n}')
    expect(bodyText({ encoding: 'text', content: 'data: x', size_bytes: 7, truncated: true })).toBe('data: x')
    const t = i18n.t.bind(i18n)
    const plain = { encoding: 'json' as const, content: {}, size_bytes: 7, truncated: false }
    expect(bodyNotes(t, plain)).toEqual([])
    expect(bodyNotes(t, { ...plain, omitted: ['vectors'] })).toEqual(['vettori omessi'])
    expect(bodyNotes(t, { ...plain, truncated: true, omitted: ['vectors'] })).toEqual(['tagliato a 1 MB', 'vettori omessi'])
    expect(bodyNotes(t, { ...plain, reassembled: true, truncated: true })).toEqual(['ricomposta dallo stream', 'tagliato a 1 MB'])
  })
})
