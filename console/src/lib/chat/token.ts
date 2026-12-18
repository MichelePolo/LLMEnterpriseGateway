/** A chat token as the Admin API issues it (`POST /organizations/{org}/chat-tokens`). */
export interface IssuedToken {
  token: string
  expires_at: string
}

/** Renew a token this long before it expires, so a request never leaves with a dying one. */
const MARGIN_MS = 60_000

/**
 * The chat token of one organization and project (ADR-0036): kept in memory only, asked
 * again shortly before it expires or when a node refuses it. Concurrent callers share
 * one request to the Admin API.
 */
export class ChatTokenSource {
  private current?: { token: string; expiresAt: number }
  private pending?: Promise<string>
  private readonly issue: () => Promise<IssuedToken>
  private readonly now: () => number

  constructor(issue: () => Promise<IssuedToken>, now: () => number = Date.now) {
    this.issue = issue
    this.now = now
  }

  /** A valid token; `fresh` asks for a new one even if the current one has time left. */
  get(fresh = false): Promise<string> {
    if (!fresh && this.current && this.current.expiresAt - this.now() > MARGIN_MS) {
      return Promise.resolve(this.current.token)
    }
    this.pending ??= this.issue()
      .then((t) => {
        this.current = { token: t.token, expiresAt: Date.parse(t.expires_at) }
        return t.token
      })
      .finally(() => {
        this.pending = undefined
      })
    return this.pending
  }
}
