import { LoaderCircle } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { ProblemAlert } from '@/components/app/problem-alert'
import { Button } from '@/components/ui/button'

/** Whole-page loading or error, before the shell can be drawn. */
export function FullPageState({ error, onRetry }: { error?: unknown; onRetry?: () => void }) {
  const { t } = useTranslation()
  return (
    <div className="flex min-h-svh items-center justify-center p-6">
      {error ? (
        <div className="grid w-full max-w-md gap-3">
          <ProblemAlert error={error} />
          {onRetry && (
            <Button variant="outline" onClick={onRetry}>
              {t('common.retry')}
            </Button>
          )}
        </div>
      ) : (
        <LoaderCircle aria-label={t('common.loading')} className="text-muted-foreground size-6 animate-spin" />
      )}
    </div>
  )
}
