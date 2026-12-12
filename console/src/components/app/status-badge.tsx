import { cva, type VariantProps } from 'class-variance-authority'
import type { ComponentProps } from 'react'

import { cn } from '@/lib/utils'

/**
 * Status of an entity (provider, deployment, key...). Colors come only from the
 * semantic palette, so the badge follows light and dark themes on its own.
 */
const statusBadgeVariants = cva(
  'inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium whitespace-nowrap',
  {
    variants: {
      tone: {
        success: 'bg-success-subtle text-success-subtle-foreground',
        warning: 'bg-warning-subtle text-warning-subtle-foreground',
        info: 'bg-info-subtle text-info-subtle-foreground',
        destructive: 'bg-destructive-subtle text-destructive-subtle-foreground',
        neutral: 'bg-muted text-muted-foreground',
      },
    },
    defaultVariants: { tone: 'neutral' },
  },
)

const dotColor = {
  success: 'bg-success',
  warning: 'bg-warning',
  info: 'bg-info',
  destructive: 'bg-destructive',
  neutral: 'bg-muted-foreground',
} as const

export type StatusTone = NonNullable<VariantProps<typeof statusBadgeVariants>['tone']>

export function StatusBadge({
  tone = 'neutral',
  className,
  children,
  ...props
}: ComponentProps<'span'> & { tone?: StatusTone }) {
  return (
    <span data-tone={tone} className={cn(statusBadgeVariants({ tone }), className)} {...props}>
      <span aria-hidden className={cn('size-1.5 rounded-full', dotColor[tone])} />
      {children}
    </span>
  )
}
