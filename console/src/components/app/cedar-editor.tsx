import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands'
import { HighlightStyle, StreamLanguage, bracketMatching, syntaxHighlighting } from '@codemirror/language'
import { lintGutter, setDiagnostics, type Diagnostic as CmDiagnostic } from '@codemirror/lint'
import { EditorState, type Text } from '@codemirror/state'
import { EditorView, keymap, lineNumbers, placeholder as placeholderExt } from '@codemirror/view'
import { tags } from '@lezer/highlight'
import { forwardRef, useEffect, useImperativeHandle, useRef } from 'react'

/** A problem in the source, 1-based, as the Admin API reports it. */
export type SourceDiagnostic = { message: string; line?: number; column?: number }

export type CedarEditorHandle = {
  /** Moves the cursor to a position and focuses the editor. */
  focusAt: (line: number, column: number) => void
}

const KEYWORDS = new Set(['permit', 'forbid', 'when', 'unless', 'in', 'has', 'like', 'is', 'if', 'then', 'else'])
const VARIABLES = new Set(['principal', 'action', 'resource', 'context'])

/** Cedar tokens, enough for highlighting: the Admin API does the real parsing. */
// oxlint-disable-next-line react/only-export-components
export const cedar = StreamLanguage.define<null>({
  name: 'cedar',
  startState: () => null,
  token(stream) {
    if (stream.eatSpace()) return null
    if (stream.match('//')) {
      stream.skipToEnd()
      return 'comment'
    }
    if (stream.match('"')) {
      let escaped = false
      while (!stream.eol()) {
        const ch = stream.next()
        if (ch === '"' && !escaped) break
        escaped = !escaped && ch === '\\'
      }
      return 'string'
    }
    if (stream.match('@')) {
      stream.match(/^[A-Za-z_][A-Za-z0-9_]*/)
      return 'meta'
    }
    if (stream.match(/^-?\d+/)) return 'number'
    const word = stream.match(/^[A-Za-z_][A-Za-z0-9_]*/) as RegExpMatchArray | null
    if (word) {
      const w = word[0]
      if (stream.match('::', false)) return 'typeName'
      if (KEYWORDS.has(w)) return 'keyword'
      if (VARIABLES.has(w)) return 'variableName.special'
      if (w === 'true' || w === 'false') return 'bool'
      return 'propertyName'
    }
    if (stream.match('::')) return 'punctuation'
    if (stream.match(/^(==|!=|<=|>=|&&|\|\||[<>!+\-*])/)) return 'operator'
    stream.next()
    return null
  },
  languageData: { commentTokens: { line: '//' } },
})

/** Colors from the semantic palette only, so light and dark themes follow by themselves. */
const highlight = HighlightStyle.define([
  { tag: tags.keyword, color: 'var(--primary)', fontWeight: '600' },
  { tag: tags.special(tags.variableName), color: 'var(--info-subtle-foreground)', fontWeight: '600' },
  { tag: tags.typeName, color: 'var(--warning-subtle-foreground)' },
  { tag: tags.string, color: 'var(--success-subtle-foreground)' },
  { tag: [tags.number, tags.bool], color: 'var(--info-subtle-foreground)' },
  { tag: tags.comment, color: 'var(--muted-foreground)', fontStyle: 'italic' },
  { tag: tags.meta, color: 'var(--muted-foreground)' },
  { tag: tags.operator, color: 'var(--foreground)' },
])

const theme = EditorView.theme({
  '&': {
    minHeight: '16rem',
    border: '1px solid var(--input)',
    borderRadius: 'var(--radius-lg, 0.5rem)',
    backgroundColor: 'transparent',
    color: 'var(--foreground)',
    fontSize: '0.75rem',
  },
  '&.cm-focused': { outline: 'none', borderColor: 'var(--ring)', boxShadow: '0 0 0 3px color-mix(in oklab, var(--ring) 50%, transparent)' },
  '&[data-invalid="true"]': { borderColor: 'var(--destructive)' },
  '.cm-scroller': { fontFamily: 'var(--font-mono, ui-monospace, monospace)', lineHeight: '1.25rem', minHeight: '16rem' },
  '.cm-content': { caretColor: 'var(--foreground)', padding: '0.5rem 0' },
  '.cm-gutters': { backgroundColor: 'var(--muted)', color: 'var(--muted-foreground)', border: 'none', borderRadius: '0.5rem 0 0 0.5rem' },
  '.cm-activeLine': { backgroundColor: 'color-mix(in oklab, var(--muted) 60%, transparent)' },
  '.cm-activeLineGutter': { backgroundColor: 'var(--accent)' },
  '.cm-selectionBackground, &.cm-focused .cm-selectionBackground, ::selection': {
    backgroundColor: 'color-mix(in oklab, var(--primary) 25%, transparent) !important',
  },
  '.cm-cursor': { borderLeftColor: 'var(--foreground)' },
  '.cm-placeholder': { color: 'var(--muted-foreground)' },
  '.cm-lintRange-error': { backgroundImage: 'none', textDecoration: 'underline wavy var(--destructive)', textUnderlineOffset: '3px' },
  '.cm-lint-marker-error': { content: 'none' },
  '.cm-tooltip': { backgroundColor: 'var(--popover)', color: 'var(--popover-foreground)', border: '1px solid var(--border)', borderRadius: '0.5rem' },
  '.cm-diagnostic-error': { borderLeftColor: 'var(--destructive)' },
  '.cm-matchingBracket': { backgroundColor: 'color-mix(in oklab, var(--primary) 20%, transparent)', outline: 'none' },
})

function offsetOf(doc: Text, line: number, column: number): number {
  const l = doc.line(Math.min(Math.max(1, line), doc.lines))
  return Math.min(l.from + Math.max(0, column - 1), l.to)
}

/** Range of a diagnostic: the word at its position, or the whole line. */
// oxlint-disable-next-line react/only-export-components
export function rangeOf(doc: Text, d: SourceDiagnostic): { from: number; to: number } {
  if (!d.line) return { from: 0, to: Math.min(doc.length, doc.line(1).to) }
  const from = offsetOf(doc, d.line, d.column ?? 1)
  const line = doc.lineAt(from)
  const rest = line.text.slice(from - line.from)
  const word = /^[A-Za-z0-9_.:"]+/.exec(rest)?.[0].length ?? 0
  return word > 0 ? { from, to: from + word } : { from: line.from, to: Math.max(line.to, line.from) }
}

/** Code editor for Cedar policies, with highlighting and the Admin API diagnostics on their lines. */
export const CedarEditor = forwardRef<
  CedarEditorHandle,
  {
    value: string
    onChange: (value: string) => void
    diagnostics: SourceDiagnostic[]
    labelledBy: string
    describedBy?: string
    placeholder?: string
  }
>(function CedarEditor({ value, onChange, diagnostics, labelledBy, describedBy, placeholder }, ref) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView | null>(null)
  const onChangeRef = useRef(onChange)
  useEffect(() => {
    onChangeRef.current = onChange
  }, [onChange])

  useEffect(() => {
    if (!host.current) return
    const v = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          history(),
          bracketMatching(),
          cedar,
          syntaxHighlighting(highlight),
          lintGutter(),
          theme,
          EditorView.lineWrapping,
          keymap.of([...defaultKeymap, ...historyKeymap, indentWithTab]),
          placeholderExt(placeholder ?? ''),
          EditorView.contentAttributes.of({
            'aria-labelledby': labelledBy,
            ...(describedBy && { 'aria-describedby': describedBy }),
            spellcheck: 'false',
          }),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) onChangeRef.current(u.state.doc.toString())
          }),
        ],
      }),
    })
    view.current = v
    return () => {
      v.destroy()
      view.current = null
    }
    // The editor is created once; later values arrive through the effect below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  // A value changed from outside (a template inserted): replace the document.
  useEffect(() => {
    const v = view.current
    if (v && v.state.doc.toString() !== value) v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: value } })
  }, [value])

  useEffect(() => {
    const v = view.current
    if (!v) return
    const doc = v.state.doc
    const list: CmDiagnostic[] = diagnostics.map((d) => ({ ...rangeOf(doc, d), severity: 'error', message: d.message }))
    v.dispatch(setDiagnostics(v.state, list))
    v.dom.dataset.invalid = String(diagnostics.length > 0)
    v.contentDOM.setAttribute('aria-invalid', String(diagnostics.length > 0))
  }, [diagnostics])

  useImperativeHandle(ref, () => ({
    focusAt: (line, column) => {
      const v = view.current
      if (!v) return
      const at = offsetOf(v.state.doc, line, column)
      v.dispatch({ selection: { anchor: at }, scrollIntoView: true })
      v.focus()
    },
  }))

  return <div ref={host} data-slot="cedar-editor" />
})
