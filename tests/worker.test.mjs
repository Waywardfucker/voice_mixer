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
