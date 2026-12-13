import { describe, expect, it } from 'vitest'

import { lineOffset } from '@/pages/policies/policy-editor'

describe('lineOffset', () => {
  const text = 'forbid (principal, action, resource)\n  when { resource.lokal };\n'
  it('finds the start of a line, 1-based', () => {
    expect(lineOffset(text, 1)).toBe(0)
    expect(text.slice(lineOffset(text, 2))).toMatch(/^ {2}when/)
  })
  it('stops at the end of the text', () => {
    expect(lineOffset('one line', 5)).toBe('one line'.length)
  })
})
