import type { VChild, VElement } from 'mdlib-pure'
import { toElements } from 'mdlib-pure/adapter'
import { createElement, Fragment, type ReactNode } from 'react'

import { CodeBlock } from '@/components/app/code-block'

/** The text of a VNode, as the copy button of a code block wants it. */
export function textOf(node: VChild): string {
  if (typeof node === 'string') return node
  if (!node || !('tag' in node)) return ''
  return node.children.map(textOf).join('')
}

export function isCodeBlock(node: VChild): node is VElement {
  return typeof node === 'object' && node !== null && 'tag' in node && node.tag === 'pre'
}

/**
 * mdlib-pure's top-level VNodes as React elements, with a copy button on every code
 * block. Shared by the guides and the chat, so both copy code the same way.
 */
export function renderBlocks(nodes: VChild[], copyLabel: string): ReactNode[] {
  return nodes.map((node, i) =>
    isCodeBlock(node) ? (
      <CodeBlock key={i} text={textOf(node).replace(/\n$/, '')} copyLabel={copyLabel}>
        {toElements([node], createElement, 'react')}
      </CodeBlock>
    ) : (
      <Fragment key={i}>{toElements([node], createElement, 'react')}</Fragment>
    ),
  )
}
