import { CircleAlert } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { ApiError } from '@/api/client'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { useProblemMessage } from '@/lib/problems'

/** Shows an Admin API error: translated message for known codes, field errors listed. */
export function ProblemAlert({ error }: { error: unknown }) {
  const { t } = useTranslation()
  const message = useProblemMessage()
  if (!error) return null
  const fields = error instanceof ApiError ? (error.problem.errors ?? []) : []
  return (
    <Alert variant="destructive">
      <CircleAlert aria-hidden />
      <AlertTitle>{message(error)}</AlertTitle>
      {fields.length > 0 && (
        <AlertDescription>
          <ul className="list-disc pl-4">
            {fields.map((f) => (
              <li key={f.pointer}>
                <code className="font-mono text-xs">{f.pointer || t('problem.body')}</code>: {f.message}
              </li>
            ))}
          </ul>
        </AlertDescription>
      )}
    </Alert>
  )
}
