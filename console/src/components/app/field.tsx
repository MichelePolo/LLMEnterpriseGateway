import type { ReactNode } from 'react'

import { Label } from '@/components/ui/label'

/**
 * Label, control, hint and error of a form field. The control receives `id`,
 * `aria-describedby` and `aria-invalid` from the caller through `htmlFor`.
 */
export function Field({
  id,
  label,
  hint,
  error,
  children,
  optional,
}: {
  id: string
  label: string
  hint?: ReactNode
  error?: string
  optional?: string
  children: ReactNode
}) {
  return (
    <div className="grid content-start gap-1.5">
      <Label htmlFor={id}>
        {label}
        {optional && <span className="text-muted-foreground text-xs font-normal">{optional}</span>}
      </Label>
      {children}
      {hint && !error && (
        <p id={`${id}-hint`} className="text-muted-foreground text-xs">
          {hint}
        </p>
      )}
      {error && (
        <p id={`${id}-error`} className="text-destructive text-xs">
          {error}
        </p>
      )}
    </div>
  )
}
