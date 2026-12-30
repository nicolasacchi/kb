// `tests/fixtures/search-asks.json`: what the page Search and the command `kb search` ask, and what a pasted text is.
// Read as text by Vite (no Node typings under web/src, and the image of the web app is built without `tests/`).

export interface AskedRequest {
  kind: string;
  method: string;
  path: string;
  query?: Record<string, string>;
  body?: Record<string, unknown>;
}

export interface SearchAsks {
  own: string[];
  asks: {
    name: string;
    asked: { text: string; kind: string; project?: string; tool?: string; also?: string[]; since_unix?: number; until_unix?: number };
    requests: AskedRequest[];
    left_out?: string[];
  }[];
  words: { searched: { text: string; kinds: string[] }; body: Record<string, unknown> }[];
  pasted: { text: string; kind: string | null; ref: string | null }[];
}

const files = import.meta.glob("../../../tests/fixtures/search-asks.json", { query: "?raw", import: "default", eager: true }) as Record<
  string,
  string
>;

export const searchAsks = JSON.parse(Object.values(files)[0]) as SearchAsks;
