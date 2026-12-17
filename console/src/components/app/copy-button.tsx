import { Check, Copy } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'

/**
 * Copies a value to the clipboard and confirms it for a moment. `ariaLabel` names
 * the icon-only button when a page has several (one per address).
 */
export function CopyButton({ value, label, ariaLabel }: { value: string; label?: string; ariaLabel?: string }) {
  const { t } = useTranslation()
  const [done, setDone] = useState(false)
  return (
    <Button
      type="button"
      variant="outline"
      size={label ? 'sm' : 'icon-sm'}
      onClick={() => {
        void navigator.clipboard?.writeText(value).then(() => {
          setDone(true)
          setTimeout(() => setDone(false), 1500)
        })
      }}
      aria-label={label ? undefined : (ariaLabel ?? t('common.copy'))}
    >
      {done ? <Check aria-hidden /> : <Copy aria-hidden />}
      {label && <span>{done ? t('common.copied') : label}</span>}
    </Button>
  )
}
