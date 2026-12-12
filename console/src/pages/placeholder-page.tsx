import { Construction } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { EmptyState } from '@/components/app/empty-state'
import type { NavKey } from '@/components/app/navigation'
import { PageHeader } from '@/components/app/page-header'

/** Section whose Admin API is not implemented yet. */
export function PlaceholderPage({ section }: { section: NavKey }) {
  const { t } = useTranslation()
  return (
    <>
      <PageHeader title={t(`nav.${section}`)} />
      <EmptyState
        icon={Construction}
        title={t('placeholder.title')}
        description={t('placeholder.description')}
      />
    </>
  )
}
