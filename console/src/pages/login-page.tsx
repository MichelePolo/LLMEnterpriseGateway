import { useMutation } from '@tanstack/react-query'
import { CircleAlert, KeyRound, LogIn } from 'lucide-react'
import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Navigate, useLocation, useNavigate, useSearchParams } from 'react-router'

import { adminApi, call, type Schemas } from '@/api/client'
import { Field } from '@/components/app/field'
import { FullPageState } from '@/components/app/full-page-state'
import { ProblemAlert } from '@/components/app/problem-alert'
import { PublicLayout } from '@/components/app/public-layout'
import { Alert, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Separator } from '@/components/ui/separator'
import { useSession } from '@/auth/session'
import { useSetupStatus } from '@/auth/setup-status'
import { describedBy } from '@/lib/field'

type LoginProvider = Schemas['LoginStart']['identity_providers'][number]

/** Codes the control plane puts in `/login?error=` after a failed OIDC login. */
const LOGIN_ERRORS = [
  'login_expired',
  'login_failed',
  'identity_provider_denied',
  'identity_provider_error',
  'invalid_id_token',
  'email_not_verified',
  'domain_not_allowed',
  'identity_conflict',
  'not_a_member',
  'organization_disabled',
] as const

/** Sends the browser to the identity provider (kept apart so tests can replace it). */
// oxlint-disable-next-line react/only-export-components
export const browser = {
  go(url: string) {
    globalThis.location.assign(url)
  },
}

/**
 * Sign in: email first, then the identity provider of the organization that owns the
 * domain (ADR-0022). The personal access token stays as an alternative (ADR-0021).
 */
export function LoginPage() {
  const { t } = useTranslation()
  const location = useLocation()
  const [params] = useSearchParams()
  const setup = useSetupStatus()
  const { signedIn, loading } = useSession()

  if (setup.isPending || loading) return <FullPageState />
  if (setup.data?.required) return <Navigate to="/setup" replace />
  const from = (location.state as { from?: string } | null)?.from ?? '/'
  if (signedIn) return <Navigate to={from} replace />

  const code = params.get('error')
  const known = LOGIN_ERRORS.find((c) => c === code)
  return (
    <PublicLayout>
      <Card>
        <CardHeader>
          <CardTitle className="text-lg">{t('login.title')}</CardTitle>
          <CardDescription>{t('login.description')}</CardDescription>
        </CardHeader>
        <CardContent className="grid gap-6">
          {code && (
            <Alert variant="destructive">
              <CircleAlert aria-hidden />
              <AlertTitle>{known ? t(`login.error.${known}`) : t('login.error.login_failed')}</AlertTitle>
            </Alert>
          )}
          <EmailLogin from={from} />
          <div className="flex items-center gap-3">
            <Separator className="flex-1" />
            <span className="text-muted-foreground text-xs">{t('login.or')}</span>
            <Separator className="flex-1" />
          </div>
          <TokenLogin from={from} />
        </CardContent>
      </Card>
    </PublicLayout>
  )
}

function EmailLogin({ from }: { from: string }) {
  const { t } = useTranslation()
  const [email, setEmail] = useState('')
  const [choices, setChoices] = useState<LoginProvider[]>([])
  const start = useMutation({
    mutationFn: async (identityProviderId?: string) =>
      (
        await call(
          adminApi.POST('/auth/login', {
            body: {
              email: email.trim(),
              return_to: from,
              ...(identityProviderId && { identity_provider_id: identityProviderId }),
            },
          }),
        )
      ).data,
    onSuccess: (data) => {
      if (data.authorization_url) browser.go(data.authorization_url)
      else setChoices(data.identity_providers)
    },
  })
  const submit = (e: FormEvent) => {
    e.preventDefault()
    setChoices([])
    start.mutate(undefined)
  }
  return (
    <form className="grid gap-4" onSubmit={submit}>
      <Field id="email" label={t('login.email')} hint={t('login.emailHint')}>
        <Input
          {...describedBy('email')}
          type="email"
          autoComplete="username"
          required
          value={email}
          onChange={(e) => setEmail(e.target.value)}
          placeholder={t('login.emailPlaceholder')}
        />
      </Field>
      <ProblemAlert error={start.error} />
      {choices.length > 0 ? (
        <div className="grid gap-2" role="group" aria-label={t('login.chooseProvider')}>
          <p className="text-muted-foreground text-sm">{t('login.chooseProvider')}</p>
          {choices.map((p) => (
            <Button key={p.id} type="button" variant="outline" disabled={start.isPending} onClick={() => start.mutate(p.id)}>
              <LogIn aria-hidden />
              {t('login.continueWith', { name: p.display_name })}
            </Button>
          ))}
        </div>
      ) : (
        <Button type="submit" disabled={start.isPending || !email.trim()}>
          <LogIn aria-hidden />
          {t('login.continue')}
        </Button>
      )}
    </form>
  )
}

function TokenLogin({ from }: { from: string }) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const { login } = useSession()
  const [open, setOpen] = useState(false)
  const [value, setValue] = useState('')
  const [remember, setRemember] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)

  if (!open) {
    return (
      <Button type="button" variant="ghost" onClick={() => setOpen(true)}>
        <KeyRound aria-hidden />
        {t('login.useToken')}
      </Button>
    )
  }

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
      <Button type="submit" variant="outline" disabled={busy || !value.trim()}>
        <KeyRound aria-hidden />
        {t('login.submit')}
      </Button>
    </form>
  )
}
