import { BrowserRouter, Route, Routes } from 'react-router'

import { AppShell } from '@/components/app/app-shell'
import { NAV_SECTIONS } from '@/components/app/navigation'
import { Toaster } from '@/components/ui/sonner'
import { TooltipProvider } from '@/components/ui/tooltip'
import { NotFoundPage } from '@/pages/not-found-page'
import { OverviewPage } from '@/pages/overview-page'
import { PlaceholderPage } from '@/pages/placeholder-page'
import { ThemeProvider } from '@/theme/theme-provider'

const sections = NAV_SECTIONS.flatMap((s) => s.items).filter((i) => i.key !== 'overview')

export default function App() {
  return (
    <ThemeProvider>
      <TooltipProvider>
        <BrowserRouter>
          <Routes>
            <Route element={<AppShell />}>
              <Route index element={<OverviewPage />} />
              {sections.map((item) => (
                <Route key={item.key} path={item.path} element={<PlaceholderPage section={item.key} />} />
              ))}
              <Route path="*" element={<NotFoundPage />} />
            </Route>
          </Routes>
        </BrowserRouter>
        <Toaster />
      </TooltipProvider>
    </ThemeProvider>
  )
}
