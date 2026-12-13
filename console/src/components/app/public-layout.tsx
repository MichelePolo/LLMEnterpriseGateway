import { Waypoints } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { LanguageSwitcher } from '@/components/app/language-switcher'
import { ThemeToggle } from '@/components/app/theme-toggle'

/** Layout of the pages outside the session: first-run setup and login. */
export function PublicLayout({ children, wide }: { children: ReactNode; wide?: boolean }) {
  const { t } = useTranslation()
  return (
    <div className="bg-muted/40 flex min-h-svh flex-col">
      <header className="flex h-14 items-center gap-2 px-4">
        <div className="bg-primary text-primary-foreground flex size-8 items-center justify-center rounded-lg">
          <Waypoints aria-hidden className="size-4" />
        </div>
        <span className="text-sm font-semibold">{t('app.name')}</span>
        <div className="flex-1" />
        <LanguageSwitcher />
        <ThemeToggle />
      </header>
      <main id="main" className="flex flex-1 items-start justify-center px-4 py-10 sm:items-center">
        <div className={wide ? 'w-full max-w-2xl' : 'w-full max-w-md'}>{children}</div>
      </main>
    </div>
  )
}
