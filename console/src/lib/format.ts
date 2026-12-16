import { useTranslation } from 'react-i18next'

/** Date and time formatting in the console language. */
export function useFormat() {
  const { i18n } = useTranslation()
  const lng = i18n.resolvedLanguage ?? 'it'
  const dateTime = new Intl.DateTimeFormat(lng, { dateStyle: 'medium', timeStyle: 'short' })
  const date = new Intl.DateTimeFormat(lng, { dateStyle: 'medium' })
  const time = new Intl.DateTimeFormat(lng, { timeStyle: 'short' })
  const relative = new Intl.RelativeTimeFormat(lng, { numeric: 'auto' })
  return {
    dateTime: (iso?: string | null) => (iso ? dateTime.format(new Date(iso)) : '—'),
    date: (iso?: string | null) => (iso ? date.format(new Date(iso)) : '—'),
    time: (iso?: string | null) => (iso ? time.format(new Date(iso)) : '—'),
    /** "3 minutes ago", "in 2 days": rounded to the largest sensible unit. */
    relative: (iso?: string | null, now = Date.now()) => {
      if (!iso) return '—'
      const seconds = Math.round((new Date(iso).getTime() - now) / 1000)
      const units: [Intl.RelativeTimeFormatUnit, number][] = [
        ['day', 86400],
        ['hour', 3600],
        ['minute', 60],
      ]
      for (const [unit, size] of units) {
        if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit)
      }
      return relative.format(seconds, 'second')
    },
  }
}
