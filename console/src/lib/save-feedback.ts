import { useQueryClient } from '@tanstack/react-query'
import { useCallback } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'

import { adminApi, call, configVersionOf } from '@/api/client'

const POLL_MS = 500
const POLL_FOR_MS = 10_000

/**
 * After every write: show the new configuration version, then follow its propagation to
 * the nodes for a few seconds (dashboard.md, "ogni salvataggio mostra la nuova versione e
 * il tempo di propagazione ai nodi").
 */
export function useSaveFeedback() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  return useCallback(
    (orgId: string, response: Response, message?: string) => {
      const version = configVersionOf(response)
      void queryClient.invalidateQueries({ queryKey: ['org', orgId, 'config'] })
      const title = message ?? t('save.saved')
      if (version === null) {
        toast.success(title)
        return
      }
      const id = toast.success(title, { description: t('save.version', { version }) })
      const started = performance.now()
      const poll = async () => {
        try {
          const { data } = await call(
            adminApi.GET('/organizations/{org_id}/config/propagation', {
              params: { path: { org_id: orgId }, query: { version } },
            }),
          )
          if (data.nodes_total === 0) {
            toast.success(title, { id, description: t('save.noNodes', { version }) })
            return
          }
          const done = data.nodes_applied >= data.nodes_total
          const seconds = ((performance.now() - started) / 1000).toFixed(1)
          toast.success(title, {
            id,
            description: done
              ? t('save.propagated', { version, total: data.nodes_total, seconds })
              : t('save.propagating', { version, applied: data.nodes_applied, total: data.nodes_total }),
          })
          if (done) {
            void queryClient.invalidateQueries({ queryKey: ['org', orgId, 'config'] })
            return
          }
        } catch {
          return
        }
        if (performance.now() - started < POLL_FOR_MS) setTimeout(() => void poll(), POLL_MS)
        else toast.warning(title, { id, description: t('save.slow', { version }) })
      }
      setTimeout(() => void poll(), POLL_MS)
    },
    [queryClient, t],
  )
}
