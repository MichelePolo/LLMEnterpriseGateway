import { describe, expect, it } from 'vitest'

import en from '@/i18n/locales/en.json'
import it_ from '@/i18n/locales/it.json'

/** All dotted keys of a nested translation object. */
function keys(obj: object, prefix = ''): string[] {
  return Object.entries(obj).flatMap(([k, v]) =>
    v !== null && typeof v === 'object' ? keys(v, `${prefix}${k}.`) : [`${prefix}${k}`],
  )
}

describe('translations', () => {
  it('every language has exactly the keys of the Italian reference', () => {
    expect(keys(en).sort()).toEqual(keys(it_).sort())
  })

  it('no translation is empty', () => {
    for (const [lng, res] of Object.entries({ it: it_, en })) {
      const flat = keys(res).map((k) => k.split('.').reduce<unknown>((o, p) => (o as Record<string, unknown>)[p], res))
      expect(flat.every((v) => typeof v === 'string' && v.trim() !== ''), lng).toBe(true)
    }
  })
})
