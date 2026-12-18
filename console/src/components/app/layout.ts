/** The usual frame of a page's content: centered, with the page margins. */
export const PAGE_FRAME = 'mx-auto w-full max-w-6xl space-y-6 p-6'

/** Pages that fill the whole area beside the navigation, with no frame (the chat). */
const FULL_AREA = ['/chat']

export const fillsArea = (pathname: string) => FULL_AREA.some((p) => pathname === p || pathname.startsWith(`${p}/`))
