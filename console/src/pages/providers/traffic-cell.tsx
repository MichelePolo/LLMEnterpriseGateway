import { useTranslation } from 'react-i18next'

import type { Schemas } from '@/api/client'
import { StatusBadge } from '@/components/app/status-badge'

/** Where nodes send the requests of a provider: its own address, or the Bifrost sidecar. */
export function TrafficCell({ traffic }: { traffic: Schemas['ProviderTraffic'] }) {
  const { t } = useTranslation()
  return (
    <span className="flex min-w-0 items-center gap-2">
      {traffic.via === 'bifrost' && <StatusBadge tone="info">{t('providers.traffic.bifrost')}</StatusBadge>}
      <span className="text-muted-foreground truncate font-mono text-xs" title={traffic.address}>
        {traffic.address}
      </span>
    </span>
  )
}
