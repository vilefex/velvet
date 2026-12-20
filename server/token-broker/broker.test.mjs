import assert from "node:assert/strict";
import { test } from "node:test";
import { createBroker } from "./index.mjs";

const config = {
  shikimori: { id: "shiki-id", secret: "shiki-secret" },
  bangumi: { id: "bgm-id", secret: "bgm-secret" },
  hikka: { secret: "hikka-secret" },
  rateLimit: 5,
};

async function withBroker(fn, upstream) {
  const calls = [];
  const fakeFetch = async (url, init) => {
    calls.push({ url, init });
    return upstream ? upstream(url, init) : new Response(JSON.stringify({ access_token: "t" }), { status: 200, headers: { "content-type": "application/json" } });
  };
  const server = createBroker(config, fakeFetch);
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${server.address().port}`;
  try {
    await fn(base, calls);
  } finally {
    await new Promise((r) => server.close(r));
  }
}

const form = (o) => ({ method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded" }, body: new URLSearchParams(o).toString() });

test("adds the client secret server-side and relays the answer", async () => {
  await withBroker(async (base, calls) => {
    const res = await fetch(`${base}/shikimori/token`, form({ grant_type: "authorization_code", client_id: "shiki-id", code: "abc", redirect_uri: "velvet://auth/shikimori" }));
    assert.equal(res.status, 200);
    assert.equal((await res.json()).access_token, "t");
    assert.equal(calls[0].url, "https://shikimori.one/oauth/token");
    const sent = new URLSearchParams(calls[0].init.body);
    assert.equal(sent.get("client_secret"), "shiki-secret");
    assert.equal(sent.get("code"), "abc");
  });
});

test("bangumi refresh goes to its own token endpoint", async () => {
  await withBroker(async (base, calls) => {
    const res = await fetch(`${base}/bangumi/token`, form({ grant_type: "refresh_token", client_id: "bgm-id", refresh_token: "r" }));
    assert.equal(res.status, 200);
    assert.equal(calls[0].url, "https://bgm.tv/oauth/access_token");
    assert.equal(new URLSearchParams(calls[0].init.body).get("client_secret"), "bgm-secret");
  });
});

test("hikka exchanges the request reference with the secret", async () => {
  await withBroker(async (base, calls) => {
    const res = await fetch(`${base}/hikka/token`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ request_reference: "ref", client_secret: "attacker" }) });
    assert.equal(res.status, 200);
    assert.deepEqual(JSON.parse(calls[0].init.body), { request_reference: "ref", client_secret: "hikka-secret" });
  });
});

test("upstream rejections are passed through", async () => {
  await withBroker(
    async (base) => {
      const res = await fetch(`${base}/shikimori/token`, form({ grant_type: "authorization_code", client_id: "shiki-id", code: "bad" }));
      assert.equal(res.status, 400);
      assert.equal((await res.json()).error, "invalid_grant");
    },
    () => new Response(JSON.stringify({ error: "invalid_grant" }), { status: 400, headers: { "content-type": "application/json" } }),
  );
});

test("refuses foreign applications, other grants, unknown routes and large bodies", async () => {
  await withBroker(async (base, calls) => {
    assert.equal((await fetch(`${base}/shikimori/token`, form({ grant_type: "authorization_code", client_id: "someone-else", code: "x" }))).status, 400);
    assert.equal((await fetch(`${base}/shikimori/token`, form({ grant_type: "password", client_id: "shiki-id" }))).status, 400);
    assert.equal((await fetch(`${base}/myanimelist/token`, form({}))).status, 404);
    assert.equal((await fetch(`${base}/shikimori/token`)).status, 405);
    assert.equal((await fetch(`${base}/health`)).status, 200);
    const big = await fetch(`${base}/shikimori/token`, { method: "POST", body: "x".repeat(20000) }).catch(() => ({ status: 413 }));
    assert.equal(big.status, 413);
    assert.equal(calls.length, 0);
  });
});

test("rate limits a client", async () => {
  await withBroker(async (base) => {
    const statuses = [];
    for (let i = 0; i < 7; i++) statuses.push((await fetch(`${base}/shikimori/token`, form({ grant_type: "refresh_token", client_id: "shiki-id", refresh_token: "r" }))).status);
    assert.deepEqual(statuses.slice(-2), [429, 429]);
  });
});

test("a service without a configured secret is not served", async () => {
  const server = createBroker({ shikimori: {}, bangumi: {}, hikka: {}, rateLimit: 5 }, async () => new Response("{}"));
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const res = await fetch(`http://127.0.0.1:${server.address().port}/hikka/token`, { method: "POST", body: "{}" });
  assert.equal(res.status, 503);
  await new Promise((r) => server.close(r));
});
