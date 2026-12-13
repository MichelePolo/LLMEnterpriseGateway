import { KeyRound } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Navigate, useLocation, useNavigate } from 'react-router'

import { Field } from '@/components/app/field'
import { FullPageState } from '@/components/app/full-page-state'
import { ProblemAlert } from '@/components/app/problem-alert'
import { PublicLayout } from '@/components/app/public-layout'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useSession } from '@/auth/session'
import { useSetupStatus } from '@/auth/setup-status'
import { describedBy } from '@/lib/field'

/** Access with a personal access token until OIDC login exists (ADR-0019, ADR-0021). */
export function LoginPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const location = useLocation()
  const setup = useSetupStatus()
  const { token, login } = useSession()
  const [value, setValue] = useState('')
  const [remember, setRemember] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)

  if (setup.isPending) return <FullPageState />
  if (setup.data?.required) return <Navigate to="/setup" replace />
  const from = (location.state as { from?: string } | null)?.from ?? '/'
  if (token) return <Navigate to={from} replace />

  const submit = async (e: FormEvent) => {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await login(value.trim(), remember)
      void navigate(from, { replace: true })
    } catch (err) {
      setError(err)
    } finally {
      setBusy(false)
    }
  }

  const formatHint = value && !value.trim().startsWith('lgw_adm_') ? t('login.formatHint') : undefined
  return (
    <PublicLayout>
      <Card>
        <CardHeader>
          <CardTitle className="text-lg">{t('login.title')}</CardTitle>
          <CardDescription>{t('login.description')}</CardDescription>
        </CardHeader>
        <CardContent>
          <form className="grid gap-4" onSubmit={(e) => void submit(e)}>
            <Field id="token" label={t('login.token')} hint={formatHint ?? t('login.tokenHint')}>
              <Input
                {...describedBy('token')}
                type="password"
                autoComplete="off"
                spellCheck={false}
                required
                value={value}
                onChange={(e) => setValue(e.target.value)}
                placeholder="lgw_adm_…"
              />
            </Field>
            <div className="flex items-start gap-2">
              <Checkbox id="remember" checked={remember} onCheckedChange={(v) => setRemember(v === true)} />
              <div className="grid gap-1">
                <Label htmlFor="remember">{t('login.remember')}</Label>
                <p className="text-muted-foreground text-xs">{t('login.rememberHint')}</p>
              </div>
            </div>
            <ProblemAlert error={error} />
            <Button type="submit" disabled={busy || !value.trim()}>
              <KeyRound aria-hidden />
              {t('login.submit')}
            </Button>
            <p className="text-muted-foreground text-xs">{t('login.oidcLater')}</p>
          </form>
        </CardContent>
      </Card>
    </PublicLayout>
  )
}
