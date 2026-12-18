import type { ReactNode } from 'react'

import { CopyButton } from '@/components/app/copy-button'

/** A code block with its copy button: guide examples and code a model wrote. */
export function CodeBlock({ text, copyLabel, children }: { text: string; copyLabel: string; children: ReactNode }) {
  return (
    <div className="relative my-4">
      {children}
      <div className="absolute top-2 right-2">
        <CopyButton value={text} ariaLabel={copyLabel} />
      </div>
    </div>
  )
}
