import { CopyButton } from '@/components/app/copy-button'
import { Badge } from '@/components/ui/badge'

/**
 * An address to configure or call, written out in full with its own copy button
 * (ADR-0033). `copyLabel` names the button for screen readers, where a page has many.
 */
export function Address({ value, method, copyLabel }: { value: string; method?: string; copyLabel?: string }) {
  return (
    <div className="flex min-w-0 items-center gap-2">
      {method && (
        <Badge variant="outline" className="w-12 shrink-0 justify-center font-mono text-[0.7rem]">
          {method.toUpperCase()}
        </Badge>
      )}
      <code className="bg-muted min-w-0 flex-1 overflow-x-auto rounded-md px-2.5 py-1.5 font-mono text-xs whitespace-nowrap">
        {value}
      </code>
      <CopyButton value={value} ariaLabel={copyLabel} />
    </div>
  )
}
