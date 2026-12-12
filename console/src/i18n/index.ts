import i18n from 'i18next'
import LanguageDetector from 'i18next-browser-languagedetector'
import { initReactI18next } from 'react-i18next'

import en from './locales/en.json'
import it from './locales/it.json'

/** Languages of the console. Italian is the reference: every key exists there first. */
export const LANGUAGES = {
  it: 'Italiano',
  en: 'English',
} as const
export type Language = keyof typeof LANGUAGES

export const resources = {
  it: { translation: it },
  en: { translation: en },
} as const

void i18n
  .use(LanguageDetector)
  .use(initReactI18next)
  .init({
    resources,
    fallbackLng: 'it',
    supportedLngs: Object.keys(LANGUAGES),
    interpolation: { escapeValue: false }, // React already escapes
    detection: {
      order: ['localStorage', 'navigator'],
      lookupLocalStorage: 'lgw-language',
      caches: ['localStorage'],
    },
  })

// Keep <html lang> in step: screen readers, hyphenation and spell checking depend on it.
const syncLang = (lng: string) => {
  document.documentElement.lang = lng
}
syncLang(i18n.resolvedLanguage ?? 'it')
i18n.on('languageChanged', syncLang)

export default i18n
