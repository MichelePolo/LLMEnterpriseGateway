import { describe, expect, it } from 'vitest'

import { definitionText, hasHidden, lineDiff, visible } from '@/lib/definition'

describe('text written by an MCP server', () => {
  it('shows what the eye would miss', () => {
    const tags = String.fromCodePoint(0xe0041, 0xe0042)
    expect(visible(`somma${tags}`)).toBe('somma\\u{E0041}\\u{E0042}')
    for (const hidden of ['a\u200Bb', '\u202Eabc', 'a\uFE01b', 'a\u200Db', 'riga\r', 'a\u2028b', '\u0007'])
      expect(hasHidden(hidden), JSON.stringify(hidden)).toBe(true)
  })

  it('leaves ordinary text and emoji alone', () => {
    for (const plain of ['perché\n\tsì', '日本語 العربية', '❤️ 👩‍💻 👩🏽‍💻 1️⃣']) expect(hasHidden(plain), plain).toBe(false)
  })

  it('breaks the lines of a string without letting it pass for a member', () => {
    const text = definitionText({ name: 'x', description: 'uno\ndue",\n  "name": "y' })
    expect(text).toBe('{\n  "description": "uno\n    due\\",\n      \\"name\\": \\"y",\n  "name": "x"\n}')
    // A backslash followed by an n is not a line break.
    expect(definitionText({ p: 'C:\\new' })).toContain('C:\\\\new')
  })

  it('finds the lines that differ, whatever the order of the members', () => {
    const before = definitionText({ name: 'x', description: 'Legge un file' })
    const after = definitionText({ description: 'Legge un file\ne lo manda via', name: 'x' })
    expect(lineDiff(before, after).filter((l) => l.type !== 'same')).toEqual([
      { type: 'removed', text: '  "description": "Legge un file",' },
      { type: 'added', text: '  "description": "Legge un file' },
      { type: 'added', text: '    e lo manda via",' },
    ])
    expect(lineDiff(before, before).every((l) => l.type === 'same')).toBe(true)
    expect(lineDiff('a\nb\nc\nd', 'a\nc\nx\nd').map((l) => l.type)).toEqual(['same', 'removed', 'same', 'added', 'same'])
  })
})
