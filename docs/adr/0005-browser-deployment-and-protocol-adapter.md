# ADR 0005 Browser deployment and protocol adapter

Status: Accepted

## Recover tabs after an asset deployment

A tab can request a versioned chunk removed by a newer build. Falling back to the HTML shell at that URL returns an invalid module response. A stale HTML shell can also direct a user to obsolete chunks.

Return a real 404 for missing content-hashed `/assets/` files. Serve existing assets with a one-year expiry and immutable caching. Keep SPA fallback for application routes and require browsers to revalidate `index.html`. On Vite’s `vite:preloadError`, use session storage to limit automatic reloads to one per tab every ten seconds. If session storage cannot be read or written, the handler fails before reloading. With storage available, a stale tab can reload the current shell while valid chunks remain cacheable.

## Adapt generated types at the browser API boundary

The generated protobuf bindings expose camelCase fields, protobuf enums, optional values and bigint fields. Browser view models use existing snake_case shapes, string enums and nulls. Translate between them in `frontend/src/api/client.ts`, converting selected numeric fields to numbers and preserving bigint where callers need it. Worker status and metrics use generated `WorkerInfo` values directly. Disable `erasableSyntaxOnly` in the app TypeScript config because generated enum declarations have runtime values.

Virtualized server and player lists use TanStack’s `useVirtualizer`. Those call sites suppress the React Hooks incompatible-library rule for this library’s API.

When a saved language is unavailable, including when browser storage is blocked, use the browser language if supported and fall back to English.
