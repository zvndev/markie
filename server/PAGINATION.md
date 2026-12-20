# Cloud document lists

Both authenticated lists sort by update time descending, then document ID ascending.
Each request checks current permissions. Pages are not a frozen snapshot: refresh from
the first page to see documents that moved earlier during a scan.

- `GET /api/document-platform/documents` still returns `{ documents }` or HTTP 413 above
  the legacy list limit (default 1,000). To opt in, send `?limit=100` (integer 1–100).
  The response is `{ documents, nextCursor }`. Stop at `null`; otherwise pass the opaque
  URL-safe string unchanged as `&cursor=…` alongside the limit. Invalid, repeated or
  oversized cursors (over 512 characters), or a cursor without a limit, return HTTP 400.
- `GET /api/docs/recent` still returns `{ docs }` (default 50, limit 1–100).
  For the next page send the last row's URL-encoded `updatedAt` as `before` and its
  URL-encoded `id` as `beforeId`. Stop at a short or empty page. A timestamp alone
  still selects strictly older rows; `beforeId` without `before` returns HTTP 400.
