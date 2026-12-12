import type { LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'

import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'

/** A single figure with its label, for overview rows. */
export function StatCard({
  label,
  value,
  icon: Icon,
  footer,
}: {
  label: string
  value: ReactNode
  icon?: LucideIcon
  footer?: ReactNode
}) {
  return (
    <Card>
      <CardHeader className="flex flex-row items-center justify-between gap-2">
        <CardTitle className="text-muted-foreground text-sm font-medium">{label}</CardTitle>
        {Icon && <Icon aria-hidden className="text-muted-foreground size-4" />}
      </CardHeader>
      <CardContent className="space-y-1">
        <div className="text-2xl font-semibold tabular-nums">{value}</div>
        {footer && <div className="text-muted-foreground text-xs">{footer}</div>}
      </CardContent>
    </Card>
  )
}
