// A fake board for tests: a `fetch` that answers routes by method and path, and
// records every request.

export interface Recorded {
  method: string;
  path: string;
  query: URLSearchParams;
  body: unknown;
  headers: Record<string, string>;
  credentials: RequestCredentials | undefined;
}

type Answer = unknown | ((request: Recorded) => unknown);

/** An answer with a status other than 200, or an error body. */
export class Reply {
  constructor(
    readonly status: number,
    readonly body: unknown = null,
    readonly headers: Record<string, string> = {},
  ) {}
}

/** An answer that never comes until the request is aborted: a long poll with no news. */
export const hangs = Symbol('hangs');

export class FakeBoard {
  readonly requests: Recorded[] = [];
  private routes = new Map<string, Answer>();
  /** Requests to these paths never answer until aborted (long polls). */
  hang = new Set<string>(['/orgs/SB/changes']);

  /** `on('GET /items/SB-1', json)`; the path without `/api/v1` and the query. */
  on(route: string, answer: Answer): this {
    this.routes.set(route, answer);
    return this;
  }

  has(route: string): boolean {
    return this.routes.has(route);
  }

  fetch: typeof fetch = async (input, init) => {
    const url = new URL(String(input), 'http://board.test');
    const path = url.pathname.replace(/^\/api\/v1/, '');
    const method = init?.method ?? 'GET';
    const headers = (init?.headers ?? {}) as Record<string, string>;
    let body: unknown = null;
    if (typeof init?.body === 'string') body = JSON.parse(init.body);
    else if (init?.body != null) body = init.body;
    const request: Recorded = { method, path, query: url.searchParams, body, headers, credentials: init?.credentials };
    this.requests.push(request);
    const key = `${method} ${decodeURIComponent(path)}`;
    // The first read of the change count answers; the next ones wait for news.
    if (this.hang.has(path) && url.searchParams.has('seen')) {
      return new Promise<Response>((_, reject) => {
        init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
      });
    }
    if (!this.routes.has(key)) {
      if (path.endsWith('/changes')) return json(200, { version: 1 });
      if (path.endsWith('/messages') && method === 'GET') {
        if (url.searchParams.has('wait')) {
          return new Promise<Response>((_, reject) => {
            init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
          });
        }
        return json(200, { messages: [], assistant: { status: 'idle', idle_seconds: 600 }, changed: false });
      }
      return json(404, { error: 'not_found', message: `no route ${key}`, details: [] });
    }
    let answer = this.routes.get(key);
    if (typeof answer === 'function') answer = await (answer as (r: Recorded) => unknown)(request);
    if (answer === hangs) {
      return new Promise<Response>((_, reject) => {
        init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
      });
    }
    if (answer instanceof Reply) return json(answer.status, answer.body, answer.headers);
    return json(200, answer);
  };

  /** The requests to [route] (`POST /items/SB-1/moves`). */
  sent(route: string): Recorded[] {
    return this.requests.filter((r) => `${r.method} ${decodeURIComponent(r.path)}` === route);
  }
}

function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  if (status === 204 || body == null) return new Response(null, { status: status === 200 ? 204 : status, headers });
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...headers } });
}
