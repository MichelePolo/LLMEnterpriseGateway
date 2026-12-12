import { ChartColumn, Coins, Server } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { PageHeader } from '@/components/app/page-header'
import { StatCard } from '@/components/app/stat-card'
import { StatusBadge } from '@/components/app/status-badge'

export function OverviewPage() {
  const { t } = useTranslation()
  return (
    <>
      <PageHeader title={t('overview.title')} description={t('overview.description')} />
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <StatCard
          label={t('overview.controlPlane')}
          icon={Server}
          value={<StatusBadge tone="neutral">{t('status.unknown')}</StatusBadge>}
        />
        <StatCard label={t('overview.requests')} icon={ChartColumn} value="—" footer={t('overview.noData')} />
        <StatCard label={t('overview.spend')} icon={Coins} value="—" footer={t('overview.noData')} />
      </div>
    </>
  )
}
