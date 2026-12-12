import createClient from 'openapi-fetch'

import type { paths } from './admin'

/**
 * Typed client of the Admin API, generated from spec/openapi/admin.yaml
 * (`npm run gen:api`). The console never changes state any other way (ADR-0006).
 */
export const adminApi = createClient<paths>({ baseUrl: '/admin/v1' })
