// Velvet token broker.
//
// Shikimori, Bangumi and Hikka only hand out tokens to requests that carry the application's
// client secret. A secret inside an iOS app is not a secret, so the app sends the one-time
// authorization code (or refresh token) here and this service adds the secret before relaying the
// request to the service. Nothing is stored or logged: the broker is a stateless pass-through.
//
//   POST /shikimori/token   application/x-www-form-urlencoded  (grant_type, code | refresh_token, redirect_uri, client_id)
//   POST /bangumi/token     application/x-www-form-urlencoded  (same)
//   POST /hikka/token       application/json                   ({ "request_reference": "..." })
//   GET  /health
//
// Configuration (environment): SHIKIMORI_CLIENT_ID / SHIKIMORI_CLIENT_SECRET, BANGUMI_CLIENT_ID /
// BANGUMI_CLIENT_SECRET, HIKKA_CLIENT_SECRET, PORT (default 8787). A service without a secret is
// simply not served. Requires Node 18+, no dependencies.

import http from "node:http";
import { pathToFileURL } from "node:url";

const UPSTREAM = {
  shikimori: { url: "https://shikimori.one/oauth/token", kind: "form" },
  bangumi: { url: "https://bgm.tv/oauth/access_token", kind: "form" },
  hikka: { url: "https://api.hikka.io/auth/token", kind: "json" },
};
const GRANTS = new Set(["authorization_code", "refresh_token"]);
const MAX_BODY = 8 * 1024;
const USER_AGENT = "Velvet-token-broker/1.0";

export function configFromEnv(env = process.env) {
  return {
    port: Number(env.PORT) || 8787,
    shikimori: { id: env.SHIKIMORI_CLIENT_ID, secret: env.SHIKIMORI_CLIENT_SECRET },
    bangumi: { id: env.BANGUMI_CLIENT_ID, secret: env.BANGUMI_CLIENT_SECRET },
    hikka: { secret: env.HIKKA_CLIENT_SECRET },
    // requests per minute and client address
    rateLimit: Number(env.RATE_LIMIT) || 30,
  };
}

function send(res, status, body) {
  const text = typeof body === "string" ? body : JSON.stringify(body);
  res.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" });
  res.end(text);
}

function readBody(req) {
  return new Promise((resolve, reject) => {
    let size = 0;
    const chunks = [];
    req.on("data", (c) => {
      size += c.length;
      if (size > MAX_BODY) {
        reject(Object.assign(new Error("body too large"), { status: 413 }));
        req.destroy();
      } else chunks.push(c);
    });
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

export function createBroker(config, fetchImpl = fetch) {
  const hits = new Map();
  const limited = (ip) => {
    const minute = Math.floor(Date.now() / 60000);
    const entry = hits.get(ip);
    if (!entry || entry.minute !== minute) {
      hits.set(ip, { minute, n: 1 });
      if (hits.size > 5000) for (const [k, v] of hits) if (v.minute !== minute) hits.delete(k);
      return false;
    }
    return ++entry.n > config.rateLimit;
  };

  async function relay(res, url, init) {
    let upstream;
    try {
      upstream = await fetchImpl(url, { ...init, signal: AbortSignal.timeout(15000) });
    } catch {
      return send(res, 502, { error: "upstream_unreachable" });
    }
    const text = await upstream.text();
    // the answer (tokens or an OAuth error) goes back unchanged
    res.writeHead(upstream.status, { "Content-Type": upstream.headers.get("content-type") ?? "application/json", "Cache-Control": "no-store" });
    res.end(text);
  }

  return http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url, "http://broker");
      if (req.method === "GET" && url.pathname === "/health") return send(res, 200, { ok: true });
      const match = /^\/(shikimori|bangumi|hikka)\/token$/.exec(url.pathname);
      if (!match) return send(res, 404, { error: "not_found" });
      if (req.method !== "POST") return send(res, 405, { error: "method_not_allowed" });
      const service = match[1];
      const cfg = config[service];
      if (!cfg?.secret) return send(res, 503, { error: "service_not_configured" });
      if (limited(req.socket.remoteAddress ?? "?")) return send(res, 429, { error: "rate_limited" });
      const raw = await readBody(req);

      if (UPSTREAM[service].kind === "json") {
        let body;
        try {
          body = JSON.parse(raw);
        } catch {
          return send(res, 400, { error: "invalid_request" });
        }
        if (typeof body.request_reference !== "string" || !body.request_reference) {
          return send(res, 400, { error: "invalid_request" });
        }
        return relay(res, UPSTREAM[service].url, {
          method: "POST",
          headers: { "Content-Type": "application/json", "User-Agent": USER_AGENT },
          body: JSON.stringify({ request_reference: body.request_reference, client_secret: cfg.secret }),
        });
      }

      const form = new URLSearchParams(raw);
      if (!GRANTS.has(form.get("grant_type") ?? "")) return send(res, 400, { error: "unsupported_grant_type" });
      // The broker only works for Velvet's own application, never as a secret oracle for others.
      if (form.get("client_id") !== cfg.id) return send(res, 400, { error: "invalid_client" });
      form.set("client_secret", cfg.secret);
      return relay(res, UPSTREAM[service].url, {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded", "User-Agent": USER_AGENT },
        body: form.toString(),
      });
    } catch (e) {
      return send(res, e.status ?? 500, { error: e.status === 413 ? "payload_too_large" : "server_error" });
    }
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const config = configFromEnv();
  createBroker(config).listen(config.port, () => console.log(`velvet token broker on :${config.port}`));
}
