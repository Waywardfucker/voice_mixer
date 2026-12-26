import test from "node:test";
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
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

async function call(env, path, { method = "GET", body, token, admin, actor, headers: extraHeaders } = {}) {
  const headers = new Headers();
  if (body !== undefined) headers.set("content-type", "application/json");
  if (token) headers.set("authorization", `Bearer ${token}`);
  if (admin) headers.set("authorization", `Bearer ${env.ADMIN_API_TOKEN}`);
  if (actor) headers.set("x-admin-actor-id", String(actor));
  for (const [name, value] of Object.entries(extraHeaders || {})) headers.set(name, value);
  const request = new Request(`https://worker.test${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return worker.fetch(request, env, { waitUntil() {} });
}

function base32Decode(value) {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = "";
  for (const char of value.toUpperCase().replace(/=+$/g, "")) {
    bits += alphabet.indexOf(char).toString(2).padStart(5, "0");
  }
  const bytes = [];
  for (let offset = 0; offset + 8 <= bits.length; offset += 8) {
    bytes.push(parseInt(bits.slice(offset, offset + 8), 2));
  }
  return Buffer.from(bytes);
}

function totp(secret, now = Date.now()) {
  const message = Buffer.alloc(8);
  message.writeBigUInt64BE(BigInt(Math.floor(now / 30_000)));
  const digest = createHmac("sha1", base32Decode(secret)).update(message).digest();
  const offset = digest[digest.length - 1] & 0x0f;
  const binary = ((digest[offset] & 0x7f) << 24) |
    ((digest[offset + 1] & 0xff) << 16) |
    ((digest[offset + 2] & 0xff) << 8) |
    (digest[offset + 3] & 0xff);
  return String(binary % 1_000_000).padStart(6, "0");
}

async function callForm(env, path, form, { token, admin } = {}) {
  const headers = new Headers();
  if (token) headers.set("authorization", `Bearer ${token}`);
  if (admin) headers.set("authorization", `Bearer ${env.ADMIN_API_TOKEN}`);
  const request = new Request(`https://worker.test${path}`, { method: "POST", headers, body: form });
  return worker.fetch(request, env, { waitUntil() {} });
}

test("GitHub session, daily launch counts, and function aggregates are account scoped", async () => {
  const ctx = await setup();
  try {
    const login = await call(ctx.env, "/api/auth/session", { method: "POST", body: { accessToken: "gh_test_token_1234567890" } });
    assert.equal(login.status, 200);
    const session = await login.json();
    const refreshedResponse = await call(ctx.env, "/api/auth/session", { token: session.sessionToken });
    assert.equal(refreshedResponse.status, 200);
    const refreshed = await refreshedResponse.json();
    assert.equal(typeof refreshed.sessionToken, "string");
    assert.equal(refreshed.user.login, "test-user");
    const originalExpiry = JSON.parse(Buffer.from(session.sessionToken.split(".")[1], "base64url").toString()).exp;
    const refreshedExpiry = JSON.parse(Buffer.from(refreshed.sessionToken.split(".")[1], "base64url").toString()).exp;
    assert.ok(refreshedExpiry >= originalExpiry);

    const payload = {
      version: "0.9.1", platform: "windows", features: [{ name: "soundpad", count: 2 }], errors: [],
      counters: [{ name: "sounds_played", value: 3 }, { name: "mixer_seconds", value: 120 }],
    };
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
    assert.deepEqual(
      stats.counterTotals.map((row) => [row.metric, row.value, row.users]),
      [["mixer_seconds", 240, 1], ["sounds_played", 6, 1]],
    );

    const filtered = await (await call(ctx.env, "/api/admin/users?q=TEST&state=active", { admin: true })).json();
    assert.equal(filtered.total, 1);
    assert.equal(filtered.users[0].adminNote, "");
    const detail = await (await call(ctx.env, "/api/admin/users/4210", { admin: true })).json();
    assert.equal(detail.user.login, "test-user");
    assert.equal(detail.counters.find((row) => row.metric === "sounds_played").value, 6);
    assert.equal(detail.activity.length, 1);
    await call(ctx.env, "/api/admin/users/4210", {
      method: "PATCH", admin: true, body: { adminNote: "Постоянный участник тестов" },
    });
    const noted = await (await call(ctx.env, "/api/admin/users/4210", { admin: true })).json();
    assert.equal(noted.user.adminNote, "Постоянный участник тестов");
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

test("published notifications can be reordered and new posts appear first", async () => {
  const ctx = await setup();
  try {
    const ids = [];
    for (const title of ["Первый", "Второй", "Третий"]) {
      const response = await call(ctx.env, "/api/admin/notifications", {
        method: "POST", admin: true,
        body: { title, summary: "", body: "Текст", kind: "note", href: null, pinned: false, published: true },
      });
      ids.push((await response.json()).id);
    }
    let page = await (await call(ctx.env, "/api/notifications")).json();
    assert.deepEqual(page.notifications.map((item) => item.id), [...ids].reverse());

    assert.equal((await call(ctx.env, "/api/admin/notifications/reorder", {
      method: "POST", admin: true, body: { ids: [ids[0], ids[2], ids[1]] },
    })).status, 200);
    page = await (await call(ctx.env, "/api/notifications")).json();
    assert.deepEqual(page.notifications.map((item) => item.id), [ids[0], ids[2], ids[1]]);
    assert.equal((await call(ctx.env, "/api/admin/notifications/reorder", {
      method: "POST", admin: true, body: { ids: [ids[0], ids[0], ids[1]] },
    })).status, 400);

    const created = await call(ctx.env, "/api/admin/notifications", {
      method: "POST", admin: true,
      body: { title: "Новый", summary: "", body: "Текст", kind: "note", href: null, pinned: false, published: true },
    });
    const newId = (await created.json()).id;
    page = await (await call(ctx.env, "/api/notifications")).json();
    assert.equal(page.notifications[0].id, newId);
  } finally { ctx.restore(); }
});

test("archived notifications can be restored to the feed", async () => {
  const ctx = await setup();
  try {
    const created = await call(ctx.env, "/api/admin/notifications", {
      method: "POST", admin: true,
      body: { title: "Запись", summary: "", body: "Текст", kind: "note", href: null, pinned: false, published: true },
    });
    const { id } = await created.json();
    assert.equal((await call(ctx.env, `/api/admin/notifications/${id}`, { method: "DELETE", admin: true })).status, 200);
    assert.equal((await (await call(ctx.env, "/api/notifications")).json()).notifications.length, 0);
    const restored = await call(ctx.env, `/api/admin/notifications/${id}`, {
      method: "PATCH", admin: true, body: { archived: false },
    });
    assert.equal(restored.status, 200);
    assert.equal((await (await call(ctx.env, "/api/notifications")).json()).notifications[0].id, id);
  } finally { ctx.restore(); }
});

test("notifications can be edited and contain Markdown source without HTML execution", async () => {
  const ctx = await setup();
  try {
    const initial = { title: "Первый заголовок", summary: "Анонс", body: "Обычный текст", kind: "release", href: null, pinned: false, published: true };
    const created = await call(ctx.env, "/api/admin/notifications", { method: "POST", admin: true, body: initial });
    assert.equal(created.status, 201);
    const { id } = await created.json();

    const markdown = { ...initial, title: "Обновлено", body: "**Жирный текст**\n\n- Первый пункт\n- Второй пункт" };
    assert.equal((await call(ctx.env, `/api/admin/notifications/${id}`, { method: "PATCH", admin: true, body: markdown })).status, 200);
    const page = await (await call(ctx.env, "/api/notifications")).json();
    assert.equal(page.notifications[0].title, "Обновлено");
    assert.equal(page.notifications[0].body, markdown.body);
  } finally { ctx.restore(); }
});

test("published posts accept account-scoped reactions and cap each user at three", async () => {
  const ctx = await setup();
  try {
    const post = { title: "Новая запись", summary: "Анонс", body: "Текст", kind: "community", href: null, pinned: false, published: true };
    const created = await call(ctx.env, "/api/admin/notifications", { method: "POST", admin: true, body: post });
    const { id } = await created.json();
    const login = await call(ctx.env, "/api/auth/session", { method: "POST", body: { accessToken: "gh_test_token_1234567890" } });
    const { sessionToken } = await login.json();

    assert.equal((await call(ctx.env, `/api/notifications/${id}/reactions`, { method: "POST", body: { reaction: "👍" } })).status, 401);
    assert.equal((await call(ctx.env, `/api/notifications/${id}/reactions`, { method: "POST", token: sessionToken, body: { reaction: "<script>" } })).status, 400);

    const first = await call(ctx.env, `/api/notifications/${id}/reactions`, { method: "POST", token: sessionToken, body: { reaction: ":vm_mic:" } });
    assert.equal(first.status, 200);
    assert.deepEqual((await first.json()).reactions, [{ reaction: ":vm_mic:", count: 1, mine: true }]);
    const page = await (await call(ctx.env, "/api/notifications", { token: sessionToken })).json();
    assert.deepEqual(page.notifications[0].reactions, [{ reaction: ":vm_mic:", count: 1, mine: true }]);
    const publicPage = await (await call(ctx.env, "/api/notifications")).json();
    assert.deepEqual(publicPage.notifications[0].reactions, [{ reaction: ":vm_mic:", count: 1, mine: false }]);

    for (const reaction of ["❤️", "🎉"]) {
      assert.equal((await call(ctx.env, `/api/notifications/${id}/reactions`, { method: "POST", token: sessionToken, body: { reaction } })).status, 200);
    }
    assert.equal((await call(ctx.env, `/api/notifications/${id}/reactions`, { method: "POST", token: sessionToken, body: { reaction: ":vm_heart:" } })).status, 409);
    const removed = await call(ctx.env, `/api/notifications/${id}/reactions`, { method: "POST", token: sessionToken, body: { reaction: ":vm_mic:" } });
    assert.equal((await removed.json()).reactions.some((item) => item.reaction === ":vm_mic:"), false);
  } finally { ctx.restore(); }
});

test("only archived notifications can be permanently deleted", async () => {
  const ctx = await setup();
  try {
    const draft = { title: "В архив", summary: "", body: "Пост", kind: "note", href: null, pinned: false, published: true };
    const created = await call(ctx.env, "/api/admin/notifications", { method: "POST", admin: true, body: draft });
    const { id } = await created.json();

    const prematureDelete = await call(ctx.env, `/api/admin/notifications/${id}?permanent=true`, { method: "DELETE", admin: true });
    assert.equal(prematureDelete.status, 409);
    assert.equal((await (await call(ctx.env, "/api/notifications")).json()).notifications.length, 1);

    assert.equal((await call(ctx.env, `/api/admin/notifications/${id}`, { method: "DELETE", admin: true })).status, 200);
    assert.equal((await (await call(ctx.env, "/api/notifications")).json()).notifications.length, 0);
    assert.equal((await call(ctx.env, `/api/admin/notifications/${id}?permanent=true`, { method: "DELETE", admin: true })).status, 200);
    assert.equal((await (await call(ctx.env, "/api/admin/notifications", { admin: true })).json()).notifications.length, 0);
  } finally { ctx.restore(); }
});

test("permanent archive deletion removes media no longer used by any post", async () => {
  const ctx = await setup();
  try {
    const upload = new FormData();
    upload.append("file", new Blob([Uint8Array.from([137, 80, 78, 71, 13, 10, 26, 10])], { type: "image/png" }), "cover.png");
    const media = await (await callForm(ctx.env, "/api/admin/post-media", upload, { admin: true })).json();
    const created = await call(ctx.env, "/api/admin/notifications", {
      method: "POST", admin: true,
      body: { title: "С изображением", summary: "", body: "Текст", kind: "note", href: null, pinned: false, published: true, mediaIds: [media.id] },
    });
    const { id } = await created.json();
    const reused = await call(ctx.env, "/api/admin/notifications", {
      method: "POST", admin: true,
      body: { title: "Повторное использование", summary: "", body: "Текст", kind: "note", href: null, pinned: false, published: true, mediaIds: [media.id] },
    });
    const { id: secondId } = await reused.json();
    await call(ctx.env, `/api/admin/notifications/${id}`, { method: "DELETE", admin: true });
    const removed = await call(ctx.env, `/api/admin/notifications/${id}?permanent=true`, { method: "DELETE", admin: true });
    assert.equal(removed.status, 200);
    assert.equal((await call(ctx.env, `/api/admin/post-media/${media.id}`, { method: "GET", admin: true })).status, 200);
    await call(ctx.env, `/api/admin/notifications/${secondId}`, { method: "DELETE", admin: true });
    await call(ctx.env, `/api/admin/notifications/${secondId}?permanent=true`, { method: "DELETE", admin: true });
    assert.equal((await call(ctx.env, `/api/admin/post-media/${media.id}`, { method: "GET", admin: true })).status, 404);
  } finally { ctx.restore(); }
});

test("ticket conversations are account-authenticated and filter by support status", async () => {
  const ctx = await setup();
  try {
    const login = await call(ctx.env, "/api/auth/session", { method: "POST", body: { accessToken: "gh_test_token_1234567890" } });
    const { sessionToken } = await login.json();
    const initial = await call(ctx.env, "/api/tickets", {
      method: "POST", token: sessionToken,
      body: { subject: "Нет звука", kind: "bug", body: "После обновления нет звука.\n\n**Проверил выход**." },
    });
    assert.equal(initial.status, 201);
    const { id } = await initial.json();

    assert.equal((await call(ctx.env, "/api/tickets")).status, 401);
    const open = await (await call(ctx.env, "/api/tickets?state=open", { token: sessionToken })).json();
    assert.equal(open.tickets.length, 1);
    assert.equal(open.tickets[0].subject, "Нет звука");
    assert.equal(open.tickets[0].message_count, 1);

    const adminList = await (await call(ctx.env, "/api/admin/tickets?state=open", { admin: true })).json();
    assert.equal(adminList.tickets[0].login, "test-user");
    const detail = await (await call(ctx.env, `/api/tickets/${id}`, { token: sessionToken })).json();
    assert.equal(detail.messages[0].body, "После обновления нет звука.\n\n**Проверил выход**.");

    assert.equal((await call(ctx.env, `/api/admin/tickets/${id}/messages`, {
      method: "POST", admin: true, body: { body: "Попробуйте выбрать выходное устройство в настройках." },
    })).status, 201);
    assert.equal((await call(ctx.env, `/api/admin/tickets/${id}`, {
      method: "PATCH", admin: true, body: { state: "in_progress" },
    })).status, 200);
    const inProgress = await (await call(ctx.env, "/api/tickets?state=in_progress", { token: sessionToken })).json();
    assert.equal(inProgress.tickets.length, 1);
    assert.equal(inProgress.tickets[0].message_count, 2);

    assert.equal((await call(ctx.env, `/api/admin/tickets/${id}`, {
      method: "PATCH", admin: true, body: { state: "resolved" },
    })).status, 200);
    assert.equal((await call(ctx.env, `/api/tickets/${id}/messages`, {
      method: "POST", token: sessionToken, body: { body: "Решение помогло, спасибо!" },
    })).status, 201);
    const reopened = await (await call(ctx.env, "/api/tickets?state=open", { token: sessionToken })).json();
    assert.equal(reopened.tickets.length, 1);
    assert.equal(reopened.tickets[0].message_count, 3);
  } finally { ctx.restore(); }
});

test("users can attach validated files to tickets and only owners or admins can download them", async () => {
  const ctx = await setup();
  try {
    const login = await call(ctx.env, "/api/auth/session", { method: "POST", body: { accessToken: "gh_test_token_1234567890" } });
    const { sessionToken } = await login.json();
    const form = new FormData();
    form.set("subject", "Проблема со звуком");
    form.set("kind", "bug");
    form.set("body", "Прикладываю скриншот.");
    form.append("files", new Blob([Uint8Array.from([137, 80, 78, 71, 13, 10, 26, 10])], { type: "image/png" }), "screen.png");
    const created = await callForm(ctx.env, "/api/tickets", form, { token: sessionToken });
    assert.equal(created.status, 201);
    const { id } = await created.json();
    const detail = await (await call(ctx.env, `/api/tickets/${id}`, { token: sessionToken })).json();
    assert.equal(detail.messages[0].attachments.length, 1);
    const attachment = detail.messages[0].attachments[0];
    assert.equal(attachment.name, "screen.png");
    assert.equal((await call(ctx.env, `/api/tickets/${id}/attachments/${attachment.id}`)).status, 401);
    const download = await worker.fetch(new Request(`https://worker.test/api/tickets/${id}/attachments/${attachment.id}`, {
      headers: { authorization: `Bearer ${sessionToken}` },
    }), ctx.env, { waitUntil() {} });
    assert.equal(download.status, 200);
    assert.equal(download.headers.get("content-type"), "image/png");
    assert.deepEqual([...new Uint8Array(await download.arrayBuffer())], [137, 80, 78, 71, 13, 10, 26, 10]);
    const removed = await call(ctx.env, `/api/admin/tickets/${id}`, { method: "DELETE", admin: true });
    assert.equal(removed.status, 200);
    assert.equal((await call(ctx.env, `/api/tickets/${id}`, { token: sessionToken })).status, 404);

    const invalid = new FormData();
    invalid.set("subject", "Bad"); invalid.set("kind", "bug"); invalid.set("body", "Bad file");
    invalid.append("files", new Blob(["<script>"] , { type: "text/html" }), "bad.html");
    assert.equal((await callForm(ctx.env, "/api/tickets", invalid, { token: sessionToken })).status, 400);
  } finally { ctx.restore(); }
});

test("admin can upload post images and public media only resolves while attached to a published post", async () => {
  const ctx = await setup();
  try {
    const upload = new FormData();
    upload.append("file", new Blob([Uint8Array.from([137, 80, 78, 71, 13, 10, 26, 10])], { type: "image/png" }), "cover.png");
    assert.equal((await callForm(ctx.env, "/api/admin/post-media", upload)).status, 401);
    const uploaded = await callForm(ctx.env, "/api/admin/post-media", upload, { admin: true });
    assert.equal(uploaded.status, 201);
    const media = await uploaded.json();
    const draft = { title: "Пост с изображением", summary: "", body: "Текст новости", kind: "note", href: null, pinned: false, published: true, mediaIds: [media.id] };
    assert.equal((await call(ctx.env, "/api/admin/notifications", { method: "POST", admin: true, body: draft })).status, 201);
    const page = await (await call(ctx.env, "/api/notifications")).json();
    assert.equal(page.notifications[0].media[0].name, "cover.png");
    assert.equal(page.notifications[0].media[0].mediaType, "image/png");
    const image = await worker.fetch(new Request(`https://worker.test${page.notifications[0].media[0].url}`), ctx.env, { waitUntil() {} });
    assert.equal(image.status, 200);
    assert.equal(image.headers.get("content-type"), "image/png");
    assert.equal(image.headers.get("content-length"), "8");
    assert.deepEqual([...new Uint8Array(await image.arrayBuffer())], [137, 80, 78, 71, 13, 10, 26, 10]);

    const invalid = { ...draft, title: "bad", mediaIds: [9999] };
    assert.equal((await call(ctx.env, "/api/admin/notifications", { method: "POST", admin: true, body: invalid })).status, 400);
    await call(ctx.env, `/api/admin/notifications/1`, { method: "PATCH", admin: true, body: { ...draft, published: false } });
    assert.equal((await worker.fetch(new Request(`https://worker.test/api/media/${media.id}`), ctx.env, { waitUntil() {} })).status, 404);
    assert.equal((await call(ctx.env, `/api/admin/post-media/${media.id}`, { method: "DELETE", admin: true })).status, 409);
    await call(ctx.env, `/api/admin/notifications/1`, { method: "PATCH", admin: true, body: { ...draft, published: false, mediaIds: [] } });
    assert.equal((await call(ctx.env, `/api/admin/post-media/${media.id}`, { method: "DELETE", admin: true })).status, 200);
  } finally { ctx.restore(); }
});

test("admin accounts bootstrap, authenticate, assign roles and rotate passwords and 2FA", async () => {
  const ctx = await setup();
  try {
    const ownerSecret = "JBSWY3DPEHPK3PXP";
    const ownerPassword = "owner-password-123";
    const bootstrap = await call(ctx.env, "/api/admin/accounts/bootstrap", {
      method: "POST", admin: true,
      body: { username: "Owner", displayName: "Владелец", password: ownerPassword, totpSecret: ownerSecret },
    });
    assert.equal(bootstrap.status, 201);
    const bootstrapBody = await bootstrap.json();
    const owner = bootstrapBody.account;
    assert.equal(owner.role, "owner");
    assert.equal(owner.hasTotp, true);
    assert.equal(owner.lastLoginAt, owner.updatedAt);
    assert.deepEqual(bootstrapBody.permissions, [
      "overview.read", "users.manage", "errors.manage", "posts.manage",
      "tickets.manage", "accounts.manage", "roles.manage",
    ]);
    assert.equal((await call(ctx.env, "/api/admin/accounts/bootstrap", {
      method: "POST", admin: true,
      body: { username: "another", password: ownerPassword, totpSecret: ownerSecret },
    })).status, 409);

    const ownerLogin = await call(ctx.env, "/api/admin/accounts/authenticate", {
      method: "POST", admin: true,
      body: { username: "owner", password: ownerPassword, otp: totp(ownerSecret) },
    });
    assert.equal(ownerLogin.status, 200);
    assert.equal((await call(ctx.env, "/api/admin/accounts/authenticate", {
      method: "POST", admin: true,
      body: { username: "owner", password: ownerPassword, otp: "000000" },
    })).status, 401);

    const created = await call(ctx.env, "/api/admin/accounts", {
      method: "POST", admin: true, actor: owner.id,
      body: { username: "editor", displayName: "Редактор", password: "editor-password-123", role: "editor", requireTotp: false },
    });
    assert.equal(created.status, 201);
    const editor = (await created.json()).account;
    assert.equal(editor.hasTotp, false);
    assert.equal((await call(ctx.env, "/api/admin/accounts", { admin: true, actor: editor.id })).status, 403);

    const editorLogin = await call(ctx.env, "/api/admin/accounts/authenticate", {
      method: "POST", admin: true,
      body: { username: "editor", password: "editor-password-123", otp: "" },
    });
    assert.equal(editorLogin.status, 200);
    const setup = await call(ctx.env, "/api/admin/accounts/self/totp/setup", {
      method: "POST", admin: true, actor: editor.id,
      body: { currentPassword: "editor-password-123", otp: "" },
    });
    assert.equal(setup.status, 200);
    const editorSecret = (await setup.json()).secret;
    const enable = await call(ctx.env, "/api/admin/accounts/self/totp/enable", {
      method: "POST", admin: true, actor: editor.id, body: { otp: totp(editorSecret) },
    });
    assert.equal(enable.status, 200);
    assert.equal((await enable.json()).sessionVersion, 2);

    const changed = await call(ctx.env, "/api/admin/accounts/self/password", {
      method: "POST", admin: true, actor: editor.id,
      body: { currentPassword: "editor-password-123", newPassword: "editor-password-456", otp: totp(editorSecret) },
    });
    assert.equal(changed.status, 200);
    assert.equal((await call(ctx.env, "/api/admin/accounts/authenticate", {
      method: "POST", admin: true,
      body: { username: "editor", password: "editor-password-123", otp: totp(editorSecret) },
    })).status, 401);
    assert.equal((await call(ctx.env, "/api/admin/accounts/authenticate", {
      method: "POST", admin: true,
      body: { username: "editor", password: "editor-password-456", otp: totp(editorSecret) },
    })).status, 200);

    assert.equal((await call(ctx.env, `/api/admin/accounts/${editor.id}`, {
      method: "PATCH", admin: true, actor: owner.id, body: { role: "support", active: true },
    })).status, 200);
    assert.equal((await call(ctx.env, `/api/admin/accounts/${editor.id}`, {
      method: "POST", admin: true, actor: owner.id, body: { password: "owner-reset-password-123" },
    })).status, 404);
    assert.equal((await call(ctx.env, `/api/admin/accounts/${editor.id}/reset-password`, {
      method: "POST", admin: true, actor: owner.id, body: { password: "owner-reset-password-123" },
    })).status, 200);
    const resetTotp = await call(ctx.env, `/api/admin/accounts/${editor.id}/reset-2fa`, {
      method: "POST", admin: true, actor: owner.id,
    });
    assert.equal(resetTotp.status, 200);
    const newSecret = (await resetTotp.json()).totp.secret;
    assert.equal((await call(ctx.env, "/api/admin/accounts/authenticate", {
      method: "POST", admin: true,
      body: { username: "editor", password: "owner-reset-password-123", otp: totp(newSecret) },
    })).status, 200);

    assert.equal((await call(ctx.env, `/api/admin/accounts/${owner.id}`, {
      method: "PATCH", admin: true, actor: owner.id, body: { role: "admin", active: true },
    })).status, 409);
  } finally { ctx.restore(); }
});

test("custom admin roles control permissions immediately and protect the owner role", async () => {
  const ctx = await setup();
  try {
    const bootstrap = await call(ctx.env, "/api/admin/accounts/bootstrap", {
      method: "POST", admin: true,
      body: {
        username: "owner", displayName: "Владелец", password: "owner-password-123",
        totpSecret: "JBSWY3DPEHPK3PXP",
      },
    });
    const owner = (await bootstrap.json()).account;
    const initialRoles = await (await call(ctx.env, "/api/admin/roles", { admin: true, actor: owner.id })).json();
    assert.equal(initialRoles.roles.length, 5);
    assert.deepEqual(initialRoles.roles[0].permissions, [
      "overview.read", "users.manage", "errors.manage", "posts.manage",
      "tickets.manage", "accounts.manage", "roles.manage",
    ]);

    const invalid = await call(ctx.env, "/api/admin/roles", {
      method: "POST", admin: true, actor: owner.id,
      body: { key: "bad-role", name: "Ошибка", description: "", permissions: ["database.drop"] },
    });
    assert.equal(invalid.status, 400);
    const roleResponse = await call(ctx.env, "/api/admin/roles", {
      method: "POST", admin: true, actor: owner.id,
      body: {
        key: "publisher", name: "Публикатор", description: "Готовит новости",
        permissions: ["overview.read", "posts.manage"],
      },
    });
    assert.equal(roleResponse.status, 201);
    const role = (await roleResponse.json()).role;
    assert.equal(role.builtin, false);

    const created = await call(ctx.env, "/api/admin/accounts", {
      method: "POST", admin: true, actor: owner.id,
      body: { username: "publisher", displayName: "Публикатор", password: "publisher-password-123", role: "publisher", requireTotp: false },
    });
    assert.equal(created.status, 201);
    const member = (await created.json()).account;
    const login = await call(ctx.env, "/api/admin/accounts/authenticate", {
      method: "POST", admin: true,
      body: { username: "publisher", password: "publisher-password-123", otp: "" },
    });
    const loggedIn = await login.json();
    assert.deepEqual(loggedIn.permissions, ["overview.read", "posts.manage"]);

    const draft = { title: "Новость", summary: "", body: "Текст", kind: "note", href: null, pinned: false, published: true };
    assert.equal((await call(ctx.env, "/api/admin/notifications", {
      method: "POST", admin: true, actor: member.id, body: draft,
    })).status, 201);
    assert.equal((await call(ctx.env, "/api/admin/users", { admin: true, actor: member.id })).status, 403);
    assert.equal((await call(ctx.env, "/api/admin/roles", { admin: true, actor: member.id })).status, 403);

    assert.equal((await call(ctx.env, `/api/admin/roles/${role.key}`, {
      method: "PATCH", admin: true, actor: owner.id,
      body: { permissions: ["overview.read", "tickets.manage"] },
    })).status, 200);
    const refreshed = await (await call(ctx.env, `/api/admin/accounts/me?id=${member.id}`, { admin: true })).json();
    assert.deepEqual(refreshed.permissions, ["overview.read", "tickets.manage"]);
    assert.equal((await call(ctx.env, "/api/admin/notifications", {
      method: "POST", admin: true, actor: member.id, body: { ...draft, title: "Вторая" },
    })).status, 403);
    assert.equal((await call(ctx.env, "/api/admin/tickets", { admin: true, actor: member.id })).status, 200);

    assert.equal((await call(ctx.env, `/api/admin/roles/${role.key}`, {
      method: "DELETE", admin: true, actor: owner.id,
    })).status, 409);
    assert.equal((await call(ctx.env, `/api/admin/roles/owner`, {
      method: "PATCH", admin: true, actor: owner.id, body: { permissions: [] },
    })).status, 409);
    await call(ctx.env, `/api/admin/accounts/${member.id}`, {
      method: "PATCH", admin: true, actor: owner.id, body: { role: "viewer", active: true },
    });
    assert.equal((await call(ctx.env, `/api/admin/roles/${role.key}`, {
      method: "DELETE", admin: true, actor: owner.id,
    })).status, 200);

    await call(ctx.env, "/api/admin/roles", {
      method: "POST", admin: true, actor: owner.id,
      body: { key: "team-manager", name: "Менеджер", description: "", permissions: ["accounts.manage"] },
    });
    const managerResponse = await call(ctx.env, "/api/admin/accounts", {
      method: "POST", admin: true, actor: owner.id,
      body: { username: "manager", displayName: "Менеджер", password: "manager-password-123", role: "team-manager", requireTotp: false },
    });
    const manager = (await managerResponse.json()).account;
    const forbiddenOwner = await call(ctx.env, "/api/admin/accounts", {
      method: "POST", admin: true, actor: manager.id,
      body: { username: "second-owner", displayName: "", password: "second-owner-password-123", role: "owner", requireTotp: false },
    });
    assert.equal(forbiddenOwner.status, 403);
  } finally { ctx.restore(); }
});

test("role and counter migrations preserve existing admin accounts", async () => {
  const db = new DatabaseSync(":memory:");
  try {
    db.exec("CREATE TABLE users (github_id TEXT PRIMARY KEY, login TEXT NOT NULL)");
    db.exec(await readFile(new URL("../migrations/0005_admin_accounts.sql", import.meta.url), "utf8"));
    db.prepare(
      `INSERT INTO admin_accounts
        (username, display_name, password_hash, password_salt, password_iterations, role, active, session_version, created_at, updated_at)
       VALUES ('owner', 'Владелец', 'hash', 'salt', 210000, 'owner', 1, 1, 1, 1)`,
    ).run();
    db.exec(await readFile(new URL("../migrations/0006_usage_counters_and_notes.sql", import.meta.url), "utf8"));
    db.exec(await readFile(new URL("../migrations/0007_custom_admin_roles.sql", import.meta.url), "utf8"));
    db.exec(await readFile(new URL("../migrations/0008_worker_password_iterations.sql", import.meta.url), "utf8"));
    const userColumns = db.prepare("PRAGMA table_info(users)").all().map((row) => row.name);
    assert.ok(userColumns.includes("admin_note"));
    const owner = db.prepare("SELECT id, username, role FROM admin_accounts WHERE username = 'owner'").get();
    assert.equal(owner.id, 1);
    assert.equal(owner.role, "owner");
    const iterationDefault = db.prepare(
      "SELECT dflt_value FROM pragma_table_info('admin_accounts') WHERE name = 'password_iterations'",
    ).get().dflt_value;
    assert.equal(Number(iterationDefault), 100000);
    assert.equal(db.prepare("SELECT COUNT(*) AS count FROM admin_roles WHERE builtin = 1").get().count, 5);
    db.prepare(
      "INSERT INTO admin_roles (key, name, description, permissions, builtin, sort_order, created_at, updated_at) VALUES ('custom', 'Своя', '', '[]', 0, 60, 1, 1)",
    ).run();
    db.prepare("UPDATE admin_accounts SET role = 'custom' WHERE id = 1").run();
    assert.equal(db.prepare("SELECT role FROM admin_accounts WHERE id = 1").get().role, "custom");
  } finally { db.close(); }
});

test("admin password hashing stays within the Cloudflare WebCrypto limit", async () => {
  const source = await readFile(new URL("../worker.js", import.meta.url), "utf8");
  const iterations = Number(source.match(/const ADMIN_PBKDF2_ITERATIONS = (\d+);/)?.[1]);
  assert.equal(iterations, 100000);
});
