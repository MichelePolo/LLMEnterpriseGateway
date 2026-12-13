import { useMutation, useQueryClient, type QueryKey } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { useProblemMessage } from '@/lib/problems'
import { useSaveFeedback } from '@/lib/save-feedback'

/**
 * A write without a form (delete, revoke): runs, refreshes the lists, shows the new
 * configuration version or the error as a toast.
 */
export function useAction<V>({
  orgId,
  run,
  invalidate,
  success,
}: {
  orgId?: string
  run: (vars: V) => Promise<{ response: Response }>
  invalidate: QueryKey[]
  success: string
}) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const saved = useSaveFeedback()
  const message = useProblemMessage()
  return useMutation({
    mutationFn: run,
    onSuccess: ({ response }) => {
      invalidate.forEach((queryKey) => void queryClient.invalidateQueries({ queryKey }))
      if (orgId) saved(orgId, response, success)
      else toast.success(success)
    },
    onError: (err) => toast.error(t('common.failed'), { description: message(err) }),
  })
}
