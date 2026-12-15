import { describe, expect, it } from 'vitest'

import type { PriceList, UsageReport } from '@/api/queries'
import { listStates } from '@/pages/models/price-lists'
import { chartRows, rangeOf } from '@/pages/usage-page'

type Bucket = UsageReport['buckets'][number]

function bucket(start: string, model: string, cost: string, requests = 1): Bucket {
  return {
    start,
    end: start,
    group: { model },
    requests,
    errors: 0,
    translated_requests: 0,
    input_tokens: 10,
    cached_input_tokens: 0,
    cache_write_tokens: 0,
    output_tokens: 5,
    reasoning_tokens: 0,
    estimated: false,
    cost: { amount: cost, currency: 'EUR' },
  }
}

function list(id: string, from: string, deployments: string[]): PriceList {
  return {
    id,
    organization_id: 'org',
    name: id,
    effective_from: from,
    entries: deployments.map((deployment_id) => ({ deployment_id, currency: 'EUR' })),
    created_at: from,
    updated_at: from,
  } as PriceList
}

describe('usage page', () => {
  it('turns a period into a UTC range and a bucket size', () => {
    const now = new Date('2026-12-13T15:20:00Z')
    expect(rangeOf('24h', now)).toEqual({ from: '2026-12-12T16:00:00.000Z', to: now.toISOString(), granularity: 'hour' })
    expect(rangeOf('7d', now).from).toBe('2026-12-07T00:00:00.000Z')
    expect(rangeOf('month', now).from).toBe('2026-12-01T00:00:00.000Z')
    expect(rangeOf('12m', now)).toMatchObject({ from: '2026-01-01T00:00:00.000Z', granularity: 'month' })
  })

  it('stacks the five largest groups and adds up the rest', () => {
    const series = ['a', 'b', 'c', 'd', 'e', 'f', 'g'].flatMap((m, i) => [
      bucket('2026-12-10T00:00:00Z', m, String(10 - i)),
      bucket('2026-12-11T00:00:00Z', m, '1'),
    ])
    const { rows, groups } = chartRows(series, 'model', 'cost')
    expect(groups.slice(0, 5)).toEqual(['a', 'b', 'c', 'd', 'e'])
    expect(groups).toHaveLength(6)
    expect(rows).toHaveLength(2)
    // f (5) and g (4) go to «other» on the first day.
    expect(rows[0][groups[5]]).toBe(9)
    expect(chartRows(series, 'model', 'requests').rows[1].a).toBe(1)
  })

  it('tells which price lists are in force', () => {
    const now = new Date('2026-12-13T00:00:00Z').getTime()
    const states = listStates(
      [
        list('old', '2026-01-01T00:00:00Z', ['d1', 'd2']),
        list('dec', '2026-12-01T00:00:00Z', ['d1', 'd2']),
        list('partial', '2026-12-05T00:00:00Z', ['d1']),
        list('next', '2027-01-01T00:00:00Z', ['d1']),
      ],
      now,
    )
    expect(Object.fromEntries(states)).toEqual({ next: 'future', partial: 'current', dec: 'current', old: 'superseded' })
  })
})
