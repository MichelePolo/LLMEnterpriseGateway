import { Text } from '@codemirror/state'
import { describe, expect, it } from 'vitest'

import { rangeOf } from '@/components/app/cedar-editor'

describe('rangeOf', () => {
  const doc = Text.of(['forbid (principal, action, resource)', '  when { resource.lokal };'])
  it('underlines the word at the reported position', () => {
    const r = rangeOf(doc, { message: 'x', line: 2, column: 10 })
    expect(doc.sliceString(r.from, r.to)).toBe('resource.lokal')
  })
  it('falls back to the first line without a position', () => {
    const r = rangeOf(doc, { message: 'x' })
    expect(doc.sliceString(r.from, r.to)).toBe('forbid (principal, action, resource)')
  })
  it('clamps positions past the end to the last line', () => {
    const r = rangeOf(doc, { message: 'x', line: 9, column: 99 })
    expect(doc.sliceString(r.from, r.to)).toBe('  when { resource.lokal };')
  })
})
