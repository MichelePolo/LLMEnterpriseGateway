import { Building2 } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { EmptyState } from '@/components/app/empty-state'

/** Shown by tenant pages when the user belongs to no organization. */
export function NoOrganization() {
  const { t } = useTranslation()
  return <EmptyState icon={Building2} title={t('org.none.title')} description={t('org.none.description')} />
}
