# Velvet token broker

A ~150 line, dependency-free Node (18+) service that lets the app talk to the three trackers whose token endpoint
requires a **client secret** (Shikimori, Bangumi, Hikka) without shipping that secret in the iOS app.

The app sends the one-time authorization code (or refresh token) here; the broker adds `client_secret` and relays the
request to the service, returning the answer unchanged. It is stateless, stores and logs nothing, only serves Velvet's
own client ID, only the `authorization_code` / `refresh_token` grants, limits request size and rate, and has no
route for any other service.

```
POST /shikimori/token   form: grant_type, client_id, code | refresh_token, redirect_uri
POST /bangumi/token     form: same
POST /hikka/token       json: { "request_reference": "…" }
GET  /health
```

## Run

```bash
SHIKIMORI_CLIENT_ID=… SHIKIMORI_CLIENT_SECRET=… \
BANGUMI_CLIENT_ID=…   BANGUMI_CLIENT_SECRET=…   \
HIKKA_CLIENT_SECRET=… \
PORT=8787 node server/token-broker/index.mjs
```

A service without its secret answers `503` and the app shows it as unavailable. Put the broker behind HTTPS (any
reverse proxy / platform) and set `VELVET_TOKEN_BROKER_URL` for the iOS build. Tests: `node --test server/token-broker`.
