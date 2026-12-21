import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { DatabaseSync } from "node:sqlite";
import worker from "../worker.js";

class TestD1 {
  constructor(db) { this.db = db; }
  prepare(sql) { return new TestStatement(this.db, sql); }
  async batch(statements) { return Promise.all(statements.map((statement) => statement.run())); }
}

class TestStatement {
  constructor(db, sql) { this.db = db; this.sql = sql; this.values = []; }
  bind(...values) { this.values = values; return this; }
  async first() { return this.db.prepare(this.sql).get(...this.values) || null; }
  async all() { return { results: this.db.prepare(this.sql).all(...this.values) }; }
  async run() {
    const result = this.db.prepare(this.sql).run(...this.values);
    return { meta: { changes: Number(result.changes) } };
  }
}

async function setup() {
  const db = new DatabaseSync(":memory:");
  db.exec(await readFile(new URL("../worker-schema.sql", import.meta.url), "utf8"));
  const env = {
    DB: new TestD1(db),
    AUTH_SIGNING_KEY: "integration-test-signing-key-32-bytes-long",
    ADMIN_API_TOKEN: "integration-test-admin-token-32-bytes",
  };
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    if (String(input) === "https://api.github.com/user") {
      assert.match(new Headers(init.headers).get("authorization"), /^Bearer gh_/);
      return Response.json({ id: 4210, login: "test-user" });
    }
    return originalFetch(input, init);
  };
  return { db, env, restore: () => { globalThis.fetch = originalFetch; db.close(); } };
}

async function call(env, path, { method = "GET", body, token, admin } = {}) {
  const headers = new Headers();
  if (body !== undefined) headers.set("content-type", "application/json");
  if (token) headers.set("authorization", `Bearer ${token}`);
  if (admin) headers.set("authorization", `Bearer ${env.ADMIN_API_TOKEN}`);
  const request = new Request(`https://worker.test${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return worker.fetch(request, env, { waitUntil() {} });
}

test("GitHub session, daily launch counts, and function aggregates are account scoped", async () => {
  const ctx = await setup();
  try {
    const login = await call(ctx.env, "/api/auth/session", { method: "POST", body: { accessToken: "gh_test_token_1234567890" } });
    assert.equal(login.status, 200);
    const session = await login.json();

    const payload = { version: "0.9.1", platform: "windows", features: [{ name: "soundpad", count: 2 }], errors: [] };
    assert.equal((await call(ctx.env, "/api/metrics", { method: "POST", body: payload })).status, 401);
    const first = await call(ctx.env, "/api/metrics", { method: "POST", token: session.sessionToken, body: payload });
    assert.equal(first.status, 202);
    ctx.db.prepare("UPDATE users SET last_event_at = 0 WHERE github_id = '4210'").run();
    await call(ctx.env, "/api/metrics", { method: "POST", token: session.sessionToken, body: payload });

    const users = await (await call(ctx.env, "/api/admin/users", { admin: true })).json();
    assert.equal(users.total, 1);
    assert.equal(users.users[0].login, "test-user");
    assert.equal(users.users[0].launches, 1);
    const stats = await (await call(ctx.env, "/api/admin/metrics?days=30", { admin: true })).json();
    assert.equal(stats.totalUsers, 1);
    assert.equal(stats.features[0].feature, "soundpad");
    assert.equal(stats.features[0].events, 4);
  } finally { ctx.restore(); }
});

test("moderation can ignore errors and block an account", async () => {
  const ctx = await setup();
  try {
    const login = await call(ctx.env, "/api/auth/session", { method: "POST", body: { accessToken: "gh_test_token_1234567890" } });
    const { sessionToken } = await login.json();
    const send = (code) => call(ctx.env, "/api/metrics", {
      method: "POST", token: sessionToken,
      body: { version: "0.9.1", platform: "linux", errors: [{ code, count: 1 }] },
    });
    assert.equal((await send("audio_input_unavailable")).status, 202);
    ctx.db.prepare("UPDATE users SET last_event_at = 0 WHERE github_id = '4210'").run();
    await call(ctx.env, "/api/admin/users/4210", { method: "PATCH", admin: true, body: { blocked: false, ignoreErrors: true } });
    await send("audio_output_unavailable");
    const errors = await (await call(ctx.env, "/api/admin/errors?state=all", { admin: true })).json();
    assert.equal(errors.errors.length, 1);
    ctx.db.prepare("UPDATE users SET last_event_at = 0 WHERE github_id = '4210'").run();
    await call(ctx.env, "/api/admin/users/4210", { method: "PATCH", admin: true, body: { blocked: true, ignoreErrors: true } });
    assert.equal((await send("pipewire_unavailable")).status, 401);
    const blockedLogin = await call(ctx.env, "/api/auth/session", { method: "POST", body: { accessToken: "gh_test_token_1234567890" } });
    assert.equal(blockedLogin.status, 403);
  } finally { ctx.restore(); }
});

test("notification publishing requires the admin token and public pages stay bounded", async () => {
  const ctx = await setup();
  try {
    const draft = { title: "Обновление", summary: "Коротко", body: "Полный текст", kind: "release", href: "https://example.com", pinned: false, published: true };
    assert.equal((await call(ctx.env, "/api/admin/notifications", { method: "POST", body: draft })).status, 401);
    for (let index = 0; index < 27; index++) {
      await call(ctx.env, "/api/admin/notifications", { method: "POST", admin: true, body: { ...draft, title: `Запись ${index}` } });
    }
    const first = await (await call(ctx.env, "/api/notifications?limit=25")).json();
    assert.equal(first.notifications.length, 25);
    assert.equal(first.hasMore, true);
    const older = await (await call(ctx.env, `/api/notifications?limit=25&before=${first.notifications.at(-1).id}`)).json();
    assert.equal(older.notifications.length, 2);
    assert.equal(older.hasMore, false);
    const unsafe = await call(ctx.env, "/api/admin/notifications", { method: "POST", admin: true, body: { ...draft, href: "javascript:alert(1)" } });
    assert.equal(unsafe.status, 400);
  } finally { ctx.restore(); }
});
