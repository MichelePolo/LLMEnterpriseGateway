import type { LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'

/** Shown where a list or a section has nothing to display yet. */
export function EmptyState({
  icon: Icon,
  title,
  description,
  action,
}: {
  icon: LucideIcon
  title: string
  description?: string
  action?: ReactNode
}) {
  return (
    <div className="flex flex-col items-center justify-center gap-3 rounded-xl border border-dashed p-10 text-center">
      <div className="bg-muted text-muted-foreground flex size-12 items-center justify-center rounded-full">
        <Icon aria-hidden className="size-6" />
      </div>
      <div className="space-y-1">
        <h2 className="font-medium">{title}</h2>
        {description && <p className="text-muted-foreground max-w-md text-sm">{description}</p>}
      </div>
      {action}
    </div>
  )
}
