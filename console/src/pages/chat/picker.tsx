import { ChevronDown, type LucideIcon } from 'lucide-react'

import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { cn } from '@/lib/utils'

export interface PickerOption {
  value: string
  label: string
  /** A second, quieter line under the label. */
  hint?: string
}

/**
 * A compact choice inside the message box: the current value as a quiet button that opens
 * a menu upwards, since the box sits at the bottom of the page.
 */
export function Picker({
  label,
  value,
  options,
  onChange,
  icon: Icon,
  title,
  disabled,
  shrink,
}: {
  label: string
  value: string
  options: PickerOption[]
  onChange: (value: string) => void
  icon?: LucideIcon
  title?: string
  disabled?: boolean
  /** Gives up width first when the box is narrow (the label is cut short). */
  shrink?: boolean
}) {
  const current = options.find((o) => o.value === value)?.label ?? value
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild disabled={disabled}>
        <Button type="button" variant="ghost" size="sm" className={cn('text-muted-foreground min-w-0', shrink && 'shrink')} aria-label={`${label}: ${current}`} title={title}>
          {Icon && <Icon aria-hidden />}
          <span className="truncate">{current}</span>
          <ChevronDown aria-hidden data-icon="inline-end" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent side="top" className="w-auto max-w-80 min-w-48">
        <DropdownMenuLabel>{label}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={value} onValueChange={onChange}>
          {options.map((o) => (
            <DropdownMenuRadioItem key={o.value} value={o.value} textValue={o.label}>
              <span className="grid min-w-0">
                <span className="truncate">{o.label}</span>
                {o.hint && <span className="text-muted-foreground truncate text-xs">{o.hint}</span>}
              </span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
