import { TriangleAlert } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { CopyButton } from '@/components/app/copy-button'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Label } from '@/components/ui/label'

/**
 * A secret shown once (key, access token, node token): the Admin API never returns it
 * again, so the user must confirm they saved it before moving on.
 */
export function SecretOnce({
  secret,
  onDone,
  doneLabel,
  children,
}: {
  secret: string
  onDone: () => void
  doneLabel?: string
  children?: ReactNode
}) {
  const { t } = useTranslation()
  const [saved, setSaved] = useState(false)
  return (
    <div className="grid gap-4">
      <Alert variant="warning">
        <TriangleAlert aria-hidden />
        <AlertDescription>{t('secret.warning')}</AlertDescription>
      </Alert>
      <div className="flex items-center gap-2">
        <code
          data-testid="secret-value"
          className="bg-muted flex-1 overflow-x-auto rounded-md px-2.5 py-2 font-mono text-xs break-all whitespace-pre-wrap select-all"
        >
          {secret}
        </code>
        <CopyButton value={secret} />
      </div>
      {children}
      <div className="flex items-center gap-2">
        <Checkbox id="secret-saved" checked={saved} onCheckedChange={(v) => setSaved(v === true)} />
        <Label htmlFor="secret-saved">{t('secret.saved')}</Label>
      </div>
      <div className="flex justify-end">
        <Button type="button" disabled={!saved} onClick={onDone}>
          {doneLabel ?? t('common.close')}
        </Button>
      </div>
    </div>
  )
}
