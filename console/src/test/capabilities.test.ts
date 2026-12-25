import { describe, expect, it } from 'vitest'

import { toApply, verdict, type ObservedCapability } from '@/lib/capabilities'

const seen = (outcome: ObservedCapability['outcome'], stale = false): ObservedCapability => ({
  outcome,
  code: outcome === 'passed' ? 'ok' : 'wrong_color',
  test_id: 'ctest_0000000001',
  tested_at: '2026-12-25T10:00:00Z',
  suite_version: '0.1',
  upstream_model: 'qwen4:35b',
  stale,
})

describe('capability verdicts', () => {
  it('puts the declared value next to the outcome', () => {
    expect(verdict(true, seen('passed'))).toBe('confirmed')
    expect(verdict(true, seen('failed'))).toBe('contradicted')
    expect(verdict(false, seen('passed'))).toBe('extra')
    expect(verdict(undefined, seen('failed'))).toBe('confirmedNo')
    expect(verdict(true, undefined)).toBe('untested')
  })

  it('never reads an inconclusive or stale outcome as a contradiction', () => {
    expect(verdict(true, seen('inconclusive'))).toBe('inconclusive')
    expect(verdict(true, seen('failed', true))).toBe('stale')
  })

  it('applies only the outcomes that change a declared value', () => {
    const declared = { tools: true, vision: true, reasoning: false, structured_output: true, streaming_tools: true }
    const observed = {
      tools: seen('passed'),
      vision: seen('failed'),
      reasoning: seen('passed'),
      structured_output: seen('inconclusive'),
      streaming_tools: seen('failed', true),
    }
    expect(toApply(declared, observed)).toEqual(['vision', 'reasoning'])
  })
})
