import { Building2, ChevronsUpDown } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { useOrganization } from '@/auth/organization'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { SidebarMenu, SidebarMenuButton, SidebarMenuItem } from '@/components/ui/sidebar'

/** Organization the console works on; hidden while the user belongs to only one. */
export function OrganizationSwitcher() {
  const { t } = useTranslation()
  const { current, organizations, select, showSwitcher } = useOrganization()
  if (!showSwitcher || !current) return null
  return (
    <SidebarMenu>
      <SidebarMenuItem>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <SidebarMenuButton tooltip={t('org.switch')} aria-label={t('org.switch')}>
              <Building2 aria-hidden />
              <span className="truncate">{current.name}</span>
              <ChevronsUpDown aria-hidden className="ml-auto" />
            </SidebarMenuButton>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="min-w-56">
            <DropdownMenuLabel>{t('org.switch')}</DropdownMenuLabel>
            <DropdownMenuSeparator />
            <DropdownMenuRadioGroup value={current.organization_id} onValueChange={select}>
              {organizations.map((o) => (
                <DropdownMenuRadioItem key={o.organization_id} value={o.organization_id}>
                  {o.name}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      </SidebarMenuItem>
    </SidebarMenu>
  )
}
