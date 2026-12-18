import { BookOpen, Waypoints } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Suspense } from 'react'
import { Link, NavLink, Outlet, useLocation } from 'react-router'

import { useMe } from '@/auth/session'
import { LanguageSwitcher } from '@/components/app/language-switcher'
import { fillsArea, PAGE_FRAME } from '@/components/app/layout'
import { NAV_SECTIONS, type NavRequirement } from '@/components/app/navigation'
import { useOrganization } from '@/auth/organization'
import { OrganizationSwitcher } from '@/components/app/organization-switcher'
import { ThemeToggle } from '@/components/app/theme-toggle'
import { UserMenu } from '@/components/app/user-menu'
import { Button } from '@/components/ui/button'
import { Separator } from '@/components/ui/separator'
import { Skeleton } from '@/components/ui/skeleton'
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarTrigger,
} from '@/components/ui/sidebar'
import { cn } from '@/lib/utils'

/** Layout of every signed-in page: navigation sidebar, top bar, content. */
export function AppShell() {
  const { t } = useTranslation()
  const { pathname } = useLocation()
  const me = useMe()
  const org = useOrganization()
  const allowed = (r?: NavRequirement) =>
    r === undefined ||
    (r === 'installation' && me.installation_admin) ||
    (r === 'orgAdmin' && org.isOrgAdmin) ||
    (r === 'auditor' && org.isAuditor) ||
    (r === 'reader' && org.isReader) ||
    (r === 'chat' && org.chatProjects.length > 0)
  return (
    <SidebarProvider>
      <a
        href="#main"
        className="bg-primary text-primary-foreground sr-only z-50 rounded-md px-3 py-2 focus:not-sr-only focus:fixed focus:top-2 focus:left-2"
      >
        {t('app.skipToContent')}
      </a>
      <Sidebar collapsible="icon">
        <SidebarHeader>
          <div className="flex items-center gap-2 px-2 py-1.5">
            <div className="bg-primary text-primary-foreground flex size-8 shrink-0 items-center justify-center rounded-lg">
              <Waypoints aria-hidden className="size-4" />
            </div>
            <span className="truncate text-sm font-semibold group-data-[collapsible=icon]:hidden">
              {t('app.name')}
            </span>
          </div>
          <OrganizationSwitcher />
        </SidebarHeader>
        <SidebarContent>
          {NAV_SECTIONS.map((section) => (
            <SidebarGroup key={section.key}>
              <SidebarGroupLabel>{t(`nav.section.${section.key}`)}</SidebarGroupLabel>
              <SidebarMenu>
                {section.items
                  .filter((item) => allowed(item.requires))
                  .map((item) => {
                  const active =
                    item.path === '/' ? pathname === '/' : pathname.startsWith(item.path)
                  return (
                    <SidebarMenuItem key={item.key}>
                      <SidebarMenuButton asChild isActive={active} tooltip={t(`nav.${item.key}`)}>
                        <NavLink to={item.path} end={item.path === '/'}>
                          <item.icon aria-hidden />
                          <span>{t(`nav.${item.key}`)}</span>
                        </NavLink>
                      </SidebarMenuButton>
                    </SidebarMenuItem>
                  )
                })}
              </SidebarMenu>
            </SidebarGroup>
          ))}
        </SidebarContent>
      </Sidebar>
      <SidebarInset>
        <header className="bg-background/80 sticky top-0 z-10 flex h-14 items-center gap-2 border-b px-4 backdrop-blur">
          <SidebarTrigger />
          <Separator orientation="vertical" className="mx-1 h-5" />
          <div className="flex-1" />
          <Button variant="ghost" size="icon" asChild>
            <Link to="/docs" aria-label={t('docs.title')} title={t('docs.title')}>
              <BookOpen aria-hidden />
            </Link>
          </Button>
          <LanguageSwitcher />
          <ThemeToggle />
          <UserMenu />
        </header>
        <main id="main" tabIndex={-1} className={cn(fillsArea(pathname) ? 'flex min-h-0 flex-1 flex-col' : `${PAGE_FRAME} flex-1`, 'outline-none')}>
          {/* Section pages load lazily: the shell stays while they arrive. */}
          <Suspense fallback={<Skeleton className="h-40 w-full" />}>
            <Outlet />
          </Suspense>
        </main>
      </SidebarInset>
    </SidebarProvider>
  )
}
