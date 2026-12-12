import 'i18next'

import type it from './locales/it.json'

// Typed keys: t('nav.overvieww') is a compile error.
declare module 'i18next' {
  interface CustomTypeOptions {
    defaultNS: 'translation'
    resources: { translation: typeof it }
  }
}
