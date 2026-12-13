import {
  Boxes,
  Building2,
  ChartColumn,
  KeyRound,
  LayoutDashboard,
  ScrollText,
  Server,
  Settings,
  ShieldCheck,
  type LucideIcon,
} from 'lucide-react'

/** Navigation keys double as i18n keys under `nav.` and as route paths. */
export type NavKey =
  | 'overview'
  | 'organizations'
  | 'keys'
  | 'providers'
  | 'models'
  | 'policies'
  | 'usage'
  | 'audit'
  | 'settings'

export interface NavItem {
  key: NavKey
  path: string
  icon: LucideIcon
  /** Shown only to the installation administrator. */
  installationOnly?: boolean
}

export const NAV_SECTIONS: { key: 'gateway' | 'governance'; items: NavItem[] }[] = [
  {
    key: 'gateway',
    items: [
      { key: 'overview', path: '/', icon: LayoutDashboard },
      { key: 'providers', path: '/providers', icon: Server },
      { key: 'models', path: '/models', icon: Boxes },
      { key: 'keys', path: '/keys', icon: KeyRound },
      { key: 'usage', path: '/usage', icon: ChartColumn },
    ],
  },
  {
    key: 'governance',
    items: [
      { key: 'organizations', path: '/organizations', icon: Building2 },
      { key: 'policies', path: '/policies', icon: ShieldCheck },
      { key: 'audit', path: '/audit', icon: ScrollText },
      { key: 'settings', path: '/settings', icon: Settings, installationOnly: true },
    ],
  },
]
