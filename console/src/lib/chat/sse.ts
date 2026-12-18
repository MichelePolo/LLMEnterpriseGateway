/** One server-sent event: its `event:` name (`message` when absent) and its data. */
export interface SseEvent {
  event: string
  data: string
}

/**
 * Reads a `text/event-stream` body (WHATWG HTML, server-sent events) event by event.
 * Chunks may cut a line or a multi-byte character anywhere: both are carried over.
 */
export async function* readSse(body: ReadableStream<Uint8Array>): AsyncGenerator<SseEvent> {
  const reader = body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  let event = ''
  let data: string[] = []
  try {
    for (;;) {
      const { done, value } = await reader.read()
      buffer += done ? decoder.decode() : decoder.decode(value, { stream: true })
      // A trailing CR may be the first half of a CRLF: wait for the next chunk.
      const held = !done && buffer.endsWith('\r') ? '\r' : ''
      const lines = (held ? buffer.slice(0, -1) : buffer).split(/\r\n|\r|\n/)
      // The last piece may be an unfinished line, unless the stream is over.
      buffer = done ? '' : (lines.pop() ?? '') + held
      for (const line of lines) {
        if (line === '') {
          if (data.length > 0) yield { event: event || 'message', data: data.join('\n') }
          event = ''
          data = []
          continue
        }
        if (line.startsWith(':')) continue
        const colon = line.indexOf(':')
        const field = colon === -1 ? line : line.slice(0, colon)
        let value = colon === -1 ? '' : line.slice(colon + 1)
        if (value.startsWith(' ')) value = value.slice(1)
        if (field === 'event') event = value
        else if (field === 'data') data.push(value)
      }
      if (done) {
        if (data.length > 0) yield { event: event || 'message', data: data.join('\n') }
        return
      }
    }
  } finally {
    reader.releaseLock()
  }
}
