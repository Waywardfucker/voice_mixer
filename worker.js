const API_BASE = "https://donatex.gg/api";
const CACHE_TTL = 60;
const TIMEOUT_MS = 5000;
const NOTIFICATION_PAGE_MAX = 50;
const POST_REACTIONS = new Set(["👍", "❤️", "🎉", ":vm_mic:", ":vm_heart:"]);
const METRIC_PLATFORMS = new Set(["windows", "linux", "other"]);
const FEATURE_NAMES = new Set([
  "mixer", "microphone", "noise_filter", "voice_effects", "soundpad",
  "hotkeys", "monitoring", "profiles", "updates", "notifications", "donations",
]);
const ERROR_CODES = new Set([
  "audio_input_unavailable", "audio_output_unavailable", "pipewire_unavailable",
  "sound_decode_failed", "update_failed", "notification_feed_failed",
]);

function json(data, status = 200, extra = {}) {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": `public, max-age=${CACHE_TTL}`,
      "access-control-allow-origin": "*",
      "access-control-allow-methods": "GET, POST, OPTIONS",
      "access-control-allow-headers": "authorization, content-type",
      ...extra,
    },
  });
}

function privateJson(data, status = 200, extra = {}) {
  return json(data, status, { "cache-control": "no-store", ...extra });
}

function adminAuthorized(request, env) {
  const expected = env.ADMIN_API_TOKEN;
  const supplied = request.headers.get("authorization") || "";
  return typeof expected === "string" && expected.length >= 32 &&
    supplied === `Bearer ${expected}`;
}

function base64url(bytes) {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/=/g, "").replace(/\+/g, "-").replace(/\//g, "_");
}

function decodeBase64url(value) {
  const padded = value.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((value.length + 3) % 4);
  const binary = atob(padded);
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

async function signingKey(env) {
  if (typeof env.AUTH_SIGNING_KEY !== "string" || env.AUTH_SIGNING_KEY.length < 32) return null;
  return crypto.subtle.importKey(
    "raw", new TextEncoder().encode(env.AUTH_SIGNING_KEY),
    { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"],
  );
}

async function createSession(user, env) {
  const key = await signingKey(env);
  if (!key) return null;
  const head = base64url(new TextEncoder().encode(JSON.stringify({ alg: "HS256", typ: "JWT" })));
  const payload = base64url(new TextEncoder().encode(JSON.stringify({
    sub: String(user.github_id), login: user.login,
    exp: Math.floor(Date.now() / 1000) + 30 * 24 * 60 * 60,
  })));
  const content = `${head}.${payload}`;
  const signature = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(content));
  return `${content}.${base64url(new Uint8Array(signature))}`;
}

async function sessionUser(request, env) {
  const token = (request.headers.get("authorization") || "").replace(/^Bearer\s+/i, "");
  const parts = token.split(".");
  if (parts.length !== 3) return null;
  try {
    const key = await signingKey(env);
    if (!key) return null;
    const signatureOk = await crypto.subtle.verify(
      "HMAC", key, decodeBase64url(parts[2]), new TextEncoder().encode(`${parts[0]}.${parts[1]}`),
    );
    if (!signatureOk) return null;
    const payload = JSON.parse(new TextDecoder().decode(decodeBase64url(parts[1])));
    if (!payload.sub || typeof payload.login !== "string" || payload.exp <= Date.now() / 1000) return null;
    const user = await env.DB.prepare("SELECT github_id, login, blocked, ignore_errors FROM users WHERE github_id = ?")
      .bind(String(payload.sub)).first();
    return user && !user.blocked ? user : null;
  } catch { return null; }
}

async function authApi(request, env) {
  if (!env.DB) return privateJson({ error: "storage_not_configured" }, 503);
  if (request.method === "POST") {
    if (env.LOGIN_LIMITER) {
      const ip = request.headers.get("cf-connecting-ip") || "unknown";
      const allowed = await env.LOGIN_LIMITER.limit({ key: ip });
      if (!allowed.success) return privateJson({ error: "too_many_login_attempts" }, 429);
    }
    const input = await readJson(request);
    const accessToken = input?.accessToken;
    if (typeof accessToken !== "string" || accessToken.length < 20 || accessToken.length > 500) {
      return privateJson({ error: "invalid_access_token" }, 400);
    }
    const upstreamResponse = await fetch("https://api.github.com/user", {
      headers: {
        Authorization: `Bearer ${accessToken}`,
        Accept: "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "Voice-Mixer",
      },
    });
    if (!upstreamResponse.ok) return privateJson({ error: "github_authorization_failed" }, 401);
    const profile = await upstreamResponse.json();
    if (!Number.isSafeInteger(profile.id) || typeof profile.login !== "string") {
      return privateJson({ error: "invalid_github_profile" }, 502);
    }
    const now = new Date().toISOString();
    await env.DB.prepare(
      "INSERT INTO users (github_id, login, first_seen, last_seen) VALUES (?, ?, ?, ?) ON CONFLICT(github_id) DO UPDATE SET login = excluded.login, last_seen = excluded.last_seen",
    ).bind(String(profile.id), profile.login, now, now).run();
    const user = await env.DB.prepare("SELECT github_id, login, blocked FROM users WHERE github_id = ?")
      .bind(String(profile.id)).first();
    if (user.blocked) return privateJson({ error: "account_blocked" }, 403);
    const sessionToken = await createSession(user, env);
    if (!sessionToken) return privateJson({ error: "auth_not_configured" }, 503);
    return privateJson({ sessionToken, user: { id: user.github_id, login: user.login } });
  }

  if (request.method === "GET") {
    const user = await sessionUser(request, env);
    if (!user) return privateJson({ error: "unauthorized" }, 401);
    const sessionToken = await createSession(user, env);
    if (!sessionToken) return privateJson({ error: "auth_not_configured" }, 503);
    return privateJson({ sessionToken, user: { id: user.github_id, login: user.login } });
  }
  return privateJson({ error: "method_not_allowed" }, 405);
}

function validHref(value) {
  if (value === null || value === undefined || value === "") return null;
  if (typeof value !== "string" || value.length > 500) return undefined;
  try {
    const url = new URL(value);
    return url.protocol === "https:" && !url.username && !url.password ? url.href : undefined;
  } catch { return undefined; }
}

function validText(value, max, allowEmpty = false) {
  if (typeof value !== "string") return null;
  const clean = value.trim();
  return clean.length <= max && (allowEmpty || clean.length > 0) ? clean : null;
}

async function readJson(request) {
  const length = Number(request.headers.get("content-length") || 0);
  if (length > 20000) return null;
  try { return await request.json(); } catch { return null; }
}

async function notificationApi(request, env, url) {
  if (!env.DB) return privateJson({ error: "storage_not_configured" }, 503);

  if (url.pathname === "/api/notifications" && request.method === "GET") {
    const limit = Math.max(1, Math.min(NOTIFICATION_PAGE_MAX, Number(url.searchParams.get("limit")) || 25));
    const before = Number(url.searchParams.get("before"));
    if (url.searchParams.has("before") && (!Number.isSafeInteger(before) || before < 1)) {
      return privateJson({ error: "invalid_cursor" }, 400);
    }
    const whereCursor = Number.isSafeInteger(before) && before > 0 ? " AND id < ?" : "";
    const query = `SELECT id, title, summary, body, kind, href, pinned, media, created_at
      FROM notifications WHERE published = 1 AND archived = 0${whereCursor}
      ORDER BY pinned DESC, sort_order DESC, id DESC LIMIT ?`;
    const stmt = env.DB.prepare(query);
    const result = whereCursor
      ? await stmt.bind(before, limit + 1).all()
      : await stmt.bind(limit + 1).all();
    const rows = result.results || [];
    const hasMore = rows.length > limit;
    const pageRows = rows.slice(0, limit);
    const pageIds = pageRows.map((row) => Number(row.id));
    const authHeader = request.headers.get("authorization") || "";
    const viewer = /^Bearer\s+/i.test(authHeader) ? await sessionUser(request, env) : null;
    const reactions = await notificationReactionSummary(env, pageIds, viewer?.github_id);
    const notifications = await Promise.all(pageRows.map(async (row) => ({
      id: row.id,
      title: row.title,
      summary: row.summary,
      body: row.body,
      kind: row.kind,
      href: row.href,
      pinned: Boolean(row.pinned),
      media: await mediaForIds(env, safeMediaJson(row.media)),
      reactions: reactions.get(Number(row.id)) || [],
      createdAt: new Date(Number(row.created_at) * 1000).toISOString(),
    })));
    return privateJson({ notifications, hasMore });
  }

  const reactionPath = url.pathname.match(/^\/api\/notifications\/(\d+)\/reactions$/);
  if (reactionPath && request.method === "POST") {
    const user = await sessionUser(request, env);
    if (!user) return privateJson({ error: "unauthorized" }, 401);
    const notificationId = Number(reactionPath[1]);
    if (!Number.isSafeInteger(notificationId) || notificationId < 1) {
      return privateJson({ error: "invalid_id" }, 400);
    }
    const notification = await env.DB.prepare(
      "SELECT id FROM notifications WHERE id = ? AND published = 1 AND archived = 0",
    ).bind(notificationId).first();
    if (!notification) return privateJson({ error: "notification_not_found" }, 404);
    const input = await readJson(request);
    if (!input || typeof input.reaction !== "string" || !POST_REACTIONS.has(input.reaction)) {
      return privateJson({ error: "invalid_reaction" }, 400);
    }
    const existing = await env.DB.prepare(
      "SELECT 1 FROM notification_reactions WHERE notification_id = ? AND github_id = ? AND reaction = ?",
    ).bind(notificationId, user.github_id, input.reaction).first();
    if (existing) {
      await env.DB.prepare(
        "DELETE FROM notification_reactions WHERE notification_id = ? AND github_id = ? AND reaction = ?",
      ).bind(notificationId, user.github_id, input.reaction).run();
    } else {
      const userReactions = await env.DB.prepare(
        "SELECT COUNT(*) AS count FROM notification_reactions WHERE notification_id = ? AND github_id = ?",
      ).bind(notificationId, user.github_id).first();
      if (Number(userReactions?.count || 0) >= 3) {
        return privateJson({ error: "reaction_limit" }, 409);
      }
      await env.DB.prepare(
        "INSERT INTO notification_reactions (notification_id, github_id, reaction, created_at) VALUES (?, ?, ?, ?)",
      ).bind(notificationId, user.github_id, input.reaction, Math.floor(Date.now() / 1000)).run();
    }
    const summaries = await notificationReactionSummary(env, [notificationId], user.github_id);
    return privateJson({ reactions: summaries.get(notificationId) || [] });
  }

  if (!url.pathname.startsWith("/api/admin/")) return null;
  if (!adminAuthorized(request, env)) return privateJson({ error: "unauthorized" }, 401);
  if (url.pathname === "/api/admin/post-media" && request.method === "POST") {
    const length = Number(request.headers.get("content-length") || 0);
    if (length > POST_IMAGE_LIMIT + 32_000) return privateJson({ error: "file_too_large" }, 413);
    let form;
    try { form = await request.formData(); } catch { return privateJson({ error: "invalid_upload" }, 400); }
    const file = form.get("file");
    const mediaType = String(file?.type || "").toLowerCase();
    if (!file || typeof file.arrayBuffer !== "function" || !IMAGE_TYPES.has(mediaType)) {
      return privateJson({ error: "unsupported_file_type" }, 415);
    }
    if (file.size < 1 || file.size > POST_IMAGE_LIMIT) return privateJson({ error: "file_too_large" }, 413);
    const data = new Uint8Array(await file.arrayBuffer());
    if (!validImageData(data, mediaType)) return privateJson({ error: "invalid_image" }, 400);
    const result = await env.DB.prepare(
      "INSERT INTO post_media (original_name, media_type, size, data, created_at) VALUES (?, ?, ?, ?, ?) RETURNING id",
    ).bind(safeUploadName(file.name), mediaType, data.length, data, Math.floor(Date.now() / 1000)).first();
    return privateJson({ id: result?.id, name: safeUploadName(file.name), mediaType, size: data.length }, 201);
  }
  const adminMedia = url.pathname.match(/^\/api\/admin\/post-media\/(\d+)$/);
  if (adminMedia && request.method === "GET") {
    const row = await env.DB.prepare("SELECT id, original_name, media_type, size, data FROM post_media WHERE id = ?")
      .bind(Number(adminMedia[1])).first();
    return row ? attachmentResponse(row) : privateJson({ error: "media_not_found" }, 404);
  }
  if (adminMedia && request.method === "DELETE") {
    const id = Number(adminMedia[1]);
    const rows = await env.DB.prepare("SELECT media FROM notifications").all();
    if ((rows.results || []).some((row) => safeMediaJson(row.media).includes(id))) {
      return privateJson({ error: "media_in_use" }, 409);
    }
    const result = await env.DB.prepare("DELETE FROM post_media WHERE id = ?").bind(id).run();
    return result.meta?.changes ? privateJson({ deleted: true }) : privateJson({ error: "media_not_found" }, 404);
  }
  if (url.pathname === "/api/admin/notifications" && request.method === "GET") {
    const result = await env.DB.prepare(
      "SELECT id, title, summary, body, kind, href, pinned, media, published, archived, sort_order, created_at FROM notifications ORDER BY pinned DESC, sort_order DESC, id DESC LIMIT 500",
    ).all();
    const rows = result.results || [];
    const reactions = await notificationReactionSummary(env, rows.map((row) => Number(row.id)), "");
    const notifications = await Promise.all(rows.map(async (row) => ({
      ...row,
      media: await mediaForIds(env, safeMediaJson(row.media)),
      reactions: reactions.get(Number(row.id)) || [],
    })));
    return privateJson({ notifications });
  }

  if (url.pathname === "/api/admin/notifications" && request.method === "POST") {
    const input = await readJson(request);
    if (!input) return privateJson({ error: "invalid_json" }, 400);
    const title = validText(input.title, 120);
    const summary = validText(input.summary ?? "", 280, true);
    const body = validText(input.body, 16000);
    const href = validHref(input.href);
    const mediaIds = validMediaIds(input.mediaIds);
    const kind = ["note", "important", "release", "community"].includes(input.kind) ? input.kind : null;
    if (!title || summary === null || !body || href === undefined || !kind || mediaIds === null ||
        typeof input.pinned !== "boolean" || typeof input.published !== "boolean") {
      return privateJson({ error: "invalid_notification" }, 400);
    }
    const media = await mediaForIds(env, mediaIds);
    if (media.length !== mediaIds.length) return privateJson({ error: "invalid_media" }, 400);
    const now = Math.floor(Date.now() / 1000);
    const result = await env.DB.prepare(
      `INSERT INTO notifications (title, summary, body, kind, href, pinned, media, published, sort_order, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, COALESCE((SELECT MAX(sort_order) FROM notifications WHERE published = 1 AND archived = 0), 0) + 1, ?, ?) RETURNING id`,
    ).bind(title, summary, body, kind, href, Number(input.pinned), JSON.stringify(mediaIds), Number(input.published), now, now).first();
    return privateJson({ id: result?.id }, 201);
  }

  if (url.pathname === "/api/admin/notifications/reorder" && request.method === "POST") {
    const input = await readJson(request);
    if (!input || !Array.isArray(input.ids) || input.ids.length > 500 ||
        !input.ids.every((id) => Number.isSafeInteger(id) && id > 0) || new Set(input.ids).size !== input.ids.length) {
      return privateJson({ error: "invalid_order" }, 400);
    }
    const current = await env.DB.prepare(
      "SELECT id FROM notifications WHERE published = 1 AND archived = 0",
    ).all();
    const currentIds = new Set((current.results || []).map((row) => Number(row.id)));
    if (currentIds.size !== input.ids.length || input.ids.some((id) => !currentIds.has(id))) {
      return privateJson({ error: "stale_order" }, 409);
    }
    if (input.ids.length) {
      const updates = input.ids.map((id, index) => env.DB.prepare(
          "UPDATE notifications SET sort_order = ? WHERE id = ? AND published = 1 AND archived = 0",
        ).bind(input.ids.length - index, id));
      for (let offset = 0; offset < updates.length; offset += 100) {
        await env.DB.batch(updates.slice(offset, offset + 100));
      }
    }
    return privateJson({ ok: true });
  }

  const match = url.pathname.match(/^\/api\/admin\/notifications\/(\d+)$/);
  if (match && ["PATCH", "DELETE"].includes(request.method)) {
    const id = Number(match[1]);
    if (!Number.isSafeInteger(id) || id < 1) return privateJson({ error: "invalid_id" }, 400);
    if (request.method === "DELETE") {
      const current = await env.DB.prepare("SELECT archived, media FROM notifications WHERE id = ?")
        .bind(id).first();
      if (!current) return privateJson({ error: "notification_not_found" }, 404);
      if (url.searchParams.get("permanent") === "true") {
        if (!current.archived) return privateJson({ error: "archive_before_delete" }, 409);
        const mediaIds = safeMediaJson(current.media);
        await env.DB.prepare("DELETE FROM notifications WHERE id = ? AND archived = 1").bind(id).run();
        if (mediaIds.length) {
          const remaining = await env.DB.prepare("SELECT media FROM notifications").all();
          for (const mediaId of mediaIds) {
            const stillUsed = (remaining.results || []).some((row) => safeMediaJson(row.media).includes(mediaId));
            if (!stillUsed) await env.DB.prepare("DELETE FROM post_media WHERE id = ?").bind(mediaId).run();
          }
        }
        return privateJson({ deleted: true });
      }
      await env.DB.prepare("UPDATE notifications SET archived = 1, updated_at = ? WHERE id = ?")
        .bind(Math.floor(Date.now() / 1000), id).run();
      return privateJson({ ok: true });
    }
    const input = await readJson(request);
    if (!input) return privateJson({ error: "invalid_json" }, 400);
    if (typeof input.archived === "boolean" && !Object.hasOwn(input, "title")) {
      const result = await env.DB.prepare("UPDATE notifications SET archived = ?, updated_at = ? WHERE id = ?")
        .bind(Number(input.archived), Math.floor(Date.now() / 1000), id).run();
      if (!result.meta?.changes) return privateJson({ error: "notification_not_found" }, 404);
      return privateJson({ ok: true });
    }
    const title = validText(input.title, 120);
    const summary = validText(input.summary ?? "", 280, true);
    const body = validText(input.body, 16000);
    const href = validHref(input.href);
    const existing = await env.DB.prepare("SELECT media, published, sort_order FROM notifications WHERE id = ?").bind(id).first();
    const mediaIds = input.mediaIds === undefined
      ? safeMediaJson(existing?.media)
      : validMediaIds(input.mediaIds);
    const kind = ["note", "important", "release", "community"].includes(input.kind) ? input.kind : null;
    const archived = input.archived === undefined ? null : input.archived;
    if (!title || summary === null || !body || href === undefined || !kind || mediaIds === null ||
        typeof input.pinned !== "boolean" || typeof input.published !== "boolean" ||
        (archived !== null && typeof archived !== "boolean")) {
      return privateJson({ error: "invalid_notification" }, 400);
    }
    const media = await mediaForIds(env, mediaIds);
    if (media.length !== mediaIds.length) return privateJson({ error: "invalid_media" }, 400);
    let sortOrder = Number(existing?.sort_order || 0);
    if (!existing?.published && input.published) {
      const nextOrder = await env.DB.prepare(
        "SELECT COALESCE(MAX(sort_order), 0) + 1 AS next_order FROM notifications WHERE published = 1 AND archived = 0",
      ).first();
      sortOrder = Number(nextOrder?.next_order || 1);
    }
    const result = await env.DB.prepare(
      "UPDATE notifications SET title = ?, summary = ?, body = ?, kind = ?, href = ?, pinned = ?, media = ?, published = ?, archived = COALESCE(?, archived), sort_order = ?, updated_at = ? WHERE id = ?",
    ).bind(title, summary, body, kind, href, Number(input.pinned), JSON.stringify(mediaIds), Number(input.published),
      archived === null ? null : Number(archived), sortOrder, Math.floor(Date.now() / 1000), id).run();
    if (!result.meta?.changes) return privateJson({ error: "notification_not_found" }, 404);
    return privateJson({ ok: true });
  }

  if (url.pathname === "/api/admin/metrics" && request.method === "GET") {
    const days = Math.max(1, Math.min(365, Number(url.searchParams.get("days")) || 90));
    const byVersion = await env.DB.prepare(
      "SELECT day, version, platform, launches FROM version_metrics WHERE day >= date('now', ?) ORDER BY day DESC, version, platform",
    ).bind(`-${days} days`).all();
    const byFeature = await env.DB.prepare(
      "SELECT day, feature, SUM(events) AS events, COUNT(DISTINCT github_id) AS users FROM feature_usage WHERE day >= date('now', ?) GROUP BY day, feature ORDER BY day DESC, feature",
    ).bind(`-${days} days`).all();
    const totals = await env.DB.prepare("SELECT COUNT(*) AS users FROM users").first();
    return privateJson({
      totalUsers: totals?.users || 0,
      versions: byVersion.results || [],
      features: byFeature.results || [],
    });
  }

  if (url.pathname === "/api/admin/users" && request.method === "GET") {
    const count = await env.DB.prepare("SELECT COUNT(*) AS total FROM users").first();
    const result = await env.DB.prepare(
      "SELECT github_id AS id, login, first_seen AS firstSeen, last_seen AS lastSeen, launches, blocked, ignore_errors AS ignoreErrors FROM users ORDER BY launches DESC, last_seen DESC LIMIT 30",
    ).all();
    return privateJson({ total: count?.total || 0, users: result.results || [] });
  }

  if (url.pathname === "/api/admin/errors" && request.method === "GET") {
    const state = url.searchParams.get("state") || "new";
    if (!["new", "ignored", "resolved", "all"].includes(state)) return privateJson({ error: "invalid_state" }, 400);
    const query = state === "all"
      ? "SELECT id, day, github_id AS userId, login, version, platform, code, occurrences, created_at AS createdAt, state FROM error_reports ORDER BY created_at DESC LIMIT 200"
      : "SELECT id, day, github_id AS userId, login, version, platform, code, occurrences, created_at AS createdAt, state FROM error_reports WHERE state = ? ORDER BY created_at DESC LIMIT 200";
    const result = state === "all" ? await env.DB.prepare(query).all() : await env.DB.prepare(query).bind(state).all();
    return privateJson({ errors: result.results || [] });
  }

  const userMatch = url.pathname.match(/^\/api\/admin\/users\/(\d+)$/);
  if (userMatch && request.method === "PATCH") {
    const input = await readJson(request);
    if (!input || typeof input.blocked !== "boolean" || typeof input.ignoreErrors !== "boolean") {
      return privateJson({ error: "invalid_user_flags" }, 400);
    }
    await env.DB.prepare("UPDATE users SET blocked = ?, ignore_errors = ? WHERE github_id = ?")
      .bind(Number(input.blocked), Number(input.ignoreErrors), userMatch[1]).run();
    return privateJson({ ok: true });
  }

  const errorMatch = url.pathname.match(/^\/api\/admin\/errors\/(\d+)$/);
  if (errorMatch && request.method === "PATCH") {
    const input = await readJson(request);
    if (!input || !["new", "ignored", "resolved"].includes(input.state)) {
      return privateJson({ error: "invalid_error_state" }, 400);
    }
    await env.DB.prepare("UPDATE error_reports SET state = ? WHERE id = ?")
      .bind(input.state, Number(errorMatch[1])).run();
    return privateJson({ ok: true });
  }
  return privateJson({ error: "not_found" }, 404);
}

const TICKET_STATES = new Set(["open", "in_progress", "resolved"]);
const TICKET_KINDS = new Set(["bug", "question", "idea", "other"]);

function validTicketFilter(url) {
  const state = url.searchParams.get("state") || "all";
  return state === "all" || TICKET_STATES.has(state) ? state : null;
}

const TICKET_LIST_FIELDS = `
  t.id, t.subject, t.kind, t.state, t.created_at, t.updated_at,
  t.login, t.github_id,
  (SELECT body FROM support_messages WHERE ticket_id = t.id ORDER BY id DESC LIMIT 1) AS last_message,
  (SELECT COUNT(*) FROM support_messages WHERE ticket_id = t.id) AS message_count`;

async function ticketMessages(env, id) {
  const result = await env.DB.prepare(
    `SELECT m.id, m.sender_type, m.sender_login, m.body, m.created_at,
      a.id AS attachment_id, a.original_name, a.media_type, a.size
      FROM support_messages m LEFT JOIN ticket_attachments a ON a.message_id = m.id
      WHERE m.ticket_id = ? ORDER BY m.id ASC, a.id ASC`,
  ).bind(id).all();
  const messages = new Map();
  for (const row of result.results || []) {
    let message = messages.get(row.id);
    if (!message) {
      message = {
        id: row.id,
        sender_type: row.sender_type,
        sender_login: row.sender_login,
        body: row.body,
        created_at: row.created_at,
        attachments: [],
      };
      messages.set(row.id, message);
    }
    if (row.attachment_id) {
      message.attachments.push({
        id: row.attachment_id,
        name: row.original_name,
        media_type: row.media_type,
        size: row.size,
      });
    }
  }
  return [...messages.values()];
}

const TICKET_FILE_LIMIT = 1024 * 1024;
const TICKET_FILES_MAX = 4;
const POST_IMAGE_LIMIT = 1024 * 1024;
const IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
const TICKET_FILE_TYPES = new Set([...IMAGE_TYPES, "text/plain", "application/pdf"]);

function safeMediaJson(value) {
  try {
    const ids = JSON.parse(value || "[]");
    return Array.isArray(ids) ? ids.filter((id) => Number.isSafeInteger(id) && id > 0).slice(0, 4) : [];
  } catch { return []; }
}

function validMediaIds(value) {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > 4) return null;
  return value.every((id) => Number.isSafeInteger(id) && id > 0) && new Set(value).size === value.length ? value : null;
}

async function mediaForIds(env, ids) {
  if (!ids.length) return [];
  const result = await env.DB.prepare(
    `SELECT id, original_name AS name, media_type AS mediaType, size FROM post_media WHERE id IN (${ids.map(() => "?").join(",")})`,
  ).bind(...ids).all();
  const byId = new Map((result.results || []).map((row) => [row.id, row]));
  return ids.map((id) => byId.get(id)).filter(Boolean).map((row) => ({ ...row, url: `/api/media/${row.id}` }));
}

function safeUploadName(value) {
  const name = String(value || "attachment").split(/[\\/]/).pop().replace(/[\u0000-\u001f\u007f]/g, "").trim();
  return name.slice(0, 120) || "attachment";
}

function validImageData(bytes, mediaType) {
  if (mediaType === "image/png") return bytes.length >= 8 && [137, 80, 78, 71, 13, 10, 26, 10].every((b, i) => bytes[i] === b);
  if (mediaType === "image/jpeg") return bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff;
  if (mediaType === "image/gif") return bytes.length >= 6 && String.fromCharCode(...bytes.slice(0, 3)) === "GIF";
  if (mediaType === "image/webp") return bytes.length >= 12 && String.fromCharCode(...bytes.slice(0, 4)) === "RIFF" && String.fromCharCode(...bytes.slice(8, 12)) === "WEBP";
  return false;
}

async function readTicketInput(request) {
  const length = Number(request.headers.get("content-length") || 0);
  if (length > TICKET_FILE_LIMIT * TICKET_FILES_MAX + 32_000) return null;
  const type = request.headers.get("content-type") || "";
  if (type.toLowerCase().startsWith("multipart/form-data")) {
    try {
      const form = await request.formData();
      return {
        subject: form.get("subject"),
        kind: form.get("kind"),
        body: form.get("body"),
        files: form.getAll("files").filter((file) => file && typeof file.arrayBuffer === "function"),
      };
    } catch { return null; }
  }
  const input = await readJson(request);
  return input ? { ...input, files: [] } : null;
}

async function prepareTicketFiles(files) {
  if (files.length > TICKET_FILES_MAX) return false;
  let total = 0;
  const prepared = [];
  for (const file of files) {
    const mediaType = String(file.type || "").toLowerCase();
    if (!TICKET_FILE_TYPES.has(mediaType) || file.size < 1 || file.size > TICKET_FILE_LIMIT) return false;
    total += file.size;
    if (total > TICKET_FILES_MAX * TICKET_FILE_LIMIT) return false;
    const data = new Uint8Array(await file.arrayBuffer());
    if (IMAGE_TYPES.has(mediaType) && !validImageData(data, mediaType)) return false;
    if (mediaType === "application/pdf" && String.fromCharCode(...data.slice(0, 5)) !== "%PDF-") return false;
    prepared.push({ file, mediaType, data });
  }
  return prepared;
}

async function saveTicketFiles(env, ticketId, messageId, files, now) {
  for (const { file, mediaType, data } of files) {
    await env.DB.prepare(
      "INSERT INTO ticket_attachments (ticket_id, message_id, original_name, media_type, size, data, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
    ).bind(ticketId, messageId, safeUploadName(file.name), mediaType, data.length, data, now).run();
  }
  return true;
}

function attachmentResponse(row) {
  const filename = encodeURIComponent(safeUploadName(row.original_name)).replace(/'/g, "%27");
  const inline = IMAGE_TYPES.has(row.media_type) ? "inline" : "attachment";
  const data = blobBytes(row.data);
  return new Response(data, {
    headers: {
      "content-type": row.media_type,
      "content-disposition": `${inline}; filename*=UTF-8''${filename}`,
      "content-length": String(data.byteLength),
      "cache-control": "private, no-store",
      "x-content-type-options": "nosniff",
      "access-control-allow-origin": "*",
      "access-control-allow-methods": "GET, OPTIONS",
      "access-control-allow-headers": "authorization, content-type",
    },
  });
}

function blobBytes(value) {
  if (value instanceof ArrayBuffer) return new Uint8Array(value.slice(0));
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
  }
  if (Array.isArray(value)) return Uint8Array.from(value);
  return new Uint8Array();
}

async function postMediaApi(request, env, url) {
  const match = url.pathname.match(/^\/api\/media\/(\d+)$/);
  if (!match) return null;
  if (request.method !== "GET") return privateJson({ error: "method_not_allowed" }, 405);
  if (!env.DB) return privateJson({ error: "storage_not_configured" }, 503);
  const id = Number(match[1]);
  if (!Number.isSafeInteger(id) || id < 1) return privateJson({ error: "invalid_id" }, 400);
  const rows = await env.DB.prepare("SELECT media FROM notifications WHERE published = 1 AND archived = 0 LIMIT 1000").all();
  const isPublished = (rows.results || []).some((row) => safeMediaJson(row.media).includes(id));
  if (!isPublished) return privateJson({ error: "media_not_found" }, 404);
  const media = await env.DB.prepare("SELECT id, original_name, media_type, size, data FROM post_media WHERE id = ?")
    .bind(id).first();
  return media ? attachmentResponse(media) : privateJson({ error: "media_not_found" }, 404);
}

async function ticketApi(request, env, url) {
  if (!env.DB) return privateJson({ error: "storage_not_configured" }, 503);
  const admin = url.pathname === "/api/admin/tickets" || url.pathname.startsWith("/api/admin/tickets/");
  const userRoute = url.pathname === "/api/tickets" || url.pathname.startsWith("/api/tickets/");
  if (!admin && !userRoute) return null;

  let user = null;
  if (admin) {
    if (!adminAuthorized(request, env)) return privateJson({ error: "unauthorized" }, 401);
  } else {
    user = await sessionUser(request, env);
    if (!user) return privateJson({ error: "unauthorized" }, 401);
  }

  if (url.pathname === "/api/tickets") {
    if (request.method === "GET") {
      const state = validTicketFilter(url);
      if (!state) return privateJson({ error: "invalid_state" }, 400);
      const whereState = state === "all" ? "" : " AND t.state = ?";
      const values = state === "all" ? [user.github_id] : [user.github_id, state];
      const result = await env.DB.prepare(
        `SELECT ${TICKET_LIST_FIELDS} FROM support_tickets t WHERE t.github_id = ?${whereState} ORDER BY t.updated_at DESC LIMIT 100`,
      ).bind(...values).all();
      return privateJson({ tickets: result.results || [] });
    }
    if (request.method !== "POST") return privateJson({ error: "method_not_allowed" }, 405);
    const input = await readTicketInput(request);
    if (!input) return privateJson({ error: "invalid_upload" }, 400);
    const subject = validText(input.subject, 160);
    const body = validText(input.body, 12000);
    const kind = TICKET_KINDS.has(input.kind) ? input.kind : null;
    if (!subject || !body || !kind) return privateJson({ error: "invalid_ticket" }, 400);
    const files = await prepareTicketFiles(input.files);
    if (files === false) return privateJson({ error: "invalid_attachment" }, 400);
    const now = Math.floor(Date.now() / 1000);
    const ticket = await env.DB.prepare(
      "INSERT INTO support_tickets (github_id, login, subject, kind, state, created_at, updated_at) VALUES (?, ?, ?, ?, 'open', ?, ?) RETURNING id",
    ).bind(user.github_id, user.login, subject, kind, now, now).first();
    if (!ticket?.id) return privateJson({ error: "ticket_create_failed" }, 500);
    await env.DB.prepare(
      "INSERT INTO support_messages (ticket_id, sender_type, sender_id, sender_login, body, created_at) VALUES (?, 'user', ?, ?, ?, ?)",
    ).bind(ticket.id, user.github_id, user.login, body, now).run();
    const firstMessage = await env.DB.prepare("SELECT id FROM support_messages WHERE ticket_id = ? ORDER BY id DESC LIMIT 1").bind(ticket.id).first();
    await saveTicketFiles(env, ticket.id, firstMessage.id, files, now);
    return privateJson({ id: ticket.id, state: "open" }, 201);
  }

  if (admin && url.pathname === "/api/admin/tickets") {
    if (request.method !== "GET") return privateJson({ error: "method_not_allowed" }, 405);
    const state = validTicketFilter(url);
    if (!state) return privateJson({ error: "invalid_state" }, 400);
    const whereState = state === "all" ? "" : " WHERE t.state = ?";
    const stmt = env.DB.prepare(
      `SELECT ${TICKET_LIST_FIELDS} FROM support_tickets t${whereState} ORDER BY t.updated_at DESC LIMIT 200`,
    );
    const result = state === "all" ? await stmt.all() : await stmt.bind(state).all();
    return privateJson({ tickets: result.results || [] });
  }

  const attachmentMatch = url.pathname.match(/^\/api\/(admin\/)?tickets\/(\d+)\/attachments\/(\d+)$/);
  if (attachmentMatch && request.method === "GET") {
    const ticketId = Number(attachmentMatch[2]);
    const attachmentId = Number(attachmentMatch[3]);
    const ticket = admin
      ? await env.DB.prepare("SELECT id FROM support_tickets WHERE id = ?").bind(ticketId).first()
      : await env.DB.prepare("SELECT id FROM support_tickets WHERE id = ? AND github_id = ?").bind(ticketId, user.github_id).first();
    if (!ticket) return privateJson({ error: "ticket_not_found" }, 404);
    const row = await env.DB.prepare(
      "SELECT id, original_name, media_type, size, data FROM ticket_attachments WHERE id = ? AND ticket_id = ?",
    ).bind(attachmentId, ticketId).first();
    return row ? attachmentResponse(row) : privateJson({ error: "attachment_not_found" }, 404);
  }

  const adminReply = url.pathname.match(/^\/api\/admin\/tickets\/(\d+)\/messages$/);
  const userReply = url.pathname.match(/^\/api\/tickets\/(\d+)\/messages$/);
  if (adminReply || userReply) {
    if (request.method !== "POST") return privateJson({ error: "method_not_allowed" }, 405);
    const id = Number((adminReply || userReply)[1]);
    if (!Number.isSafeInteger(id) || id < 1) return privateJson({ error: "invalid_id" }, 400);
    const ticket = admin
      ? await env.DB.prepare("SELECT id, state FROM support_tickets WHERE id = ?").bind(id).first()
      : await env.DB.prepare("SELECT id, state FROM support_tickets WHERE id = ? AND github_id = ?")
        .bind(id, user.github_id).first();
    if (!ticket) return privateJson({ error: "ticket_not_found" }, 404);
    const input = await readTicketInput(request);
    const body = validText(input?.body, 12000);
    if (!body) return privateJson({ error: "invalid_message" }, 400);
    const files = await prepareTicketFiles(input.files);
    if (files === false) return privateJson({ error: "invalid_attachment" }, 400);
    const senderType = admin ? "admin" : "user";
    const senderId = admin ? "admin" : user.github_id;
    const senderLogin = admin ? "Разработчик" : user.login;
    const now = Math.floor(Date.now() / 1000);
    await env.DB.prepare(
      "INSERT INTO support_messages (ticket_id, sender_type, sender_id, sender_login, body, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    ).bind(id, senderType, senderId, senderLogin, body, now).run();
    const newMessage = await env.DB.prepare("SELECT id FROM support_messages WHERE ticket_id = ? ORDER BY id DESC LIMIT 1").bind(id).first();
    await saveTicketFiles(env, id, newMessage.id, files, now);
    const state = !admin && ticket.state === "resolved" ? "open" : ticket.state;
    await env.DB.prepare("UPDATE support_tickets SET state = ?, updated_at = ? WHERE id = ?")
      .bind(state, now, id).run();
    return privateJson({ ok: true, state }, 201);
  }

  const adminTicket = url.pathname.match(/^\/api\/admin\/tickets\/(\d+)$/);
  const userTicket = url.pathname.match(/^\/api\/tickets\/(\d+)$/);
  if (adminTicket || userTicket) {
    const id = Number((adminTicket || userTicket)[1]);
    if (!Number.isSafeInteger(id) || id < 1) return privateJson({ error: "invalid_id" }, 400);
    if (request.method === "GET") {
      const ticket = admin
        ? await env.DB.prepare(`SELECT ${TICKET_LIST_FIELDS} FROM support_tickets t WHERE t.id = ?`).bind(id).first()
        : await env.DB.prepare(`SELECT ${TICKET_LIST_FIELDS} FROM support_tickets t WHERE t.id = ? AND t.github_id = ?`)
          .bind(id, user.github_id).first();
      if (!ticket) return privateJson({ error: "ticket_not_found" }, 404);
      return privateJson({ ticket, messages: await ticketMessages(env, id) });
    }
    if (admin && request.method === "DELETE") {
      const ticket = await env.DB.prepare("SELECT id FROM support_tickets WHERE id = ?").bind(id).first();
      if (!ticket) return privateJson({ error: "ticket_not_found" }, 404);
      await env.DB.prepare("DELETE FROM ticket_attachments WHERE ticket_id = ?").bind(id).run();
      await env.DB.prepare("DELETE FROM support_messages WHERE ticket_id = ?").bind(id).run();
      await env.DB.prepare("DELETE FROM support_tickets WHERE id = ?").bind(id).run();
      return privateJson({ deleted: true });
    }
    if (!admin || request.method !== "PATCH") return privateJson({ error: "method_not_allowed" }, 405);
    const input = await readJson(request);
    if (!TICKET_STATES.has(input?.state)) return privateJson({ error: "invalid_state" }, 400);
    const result = await env.DB.prepare("UPDATE support_tickets SET state = ?, updated_at = ? WHERE id = ?")
      .bind(input.state, Math.floor(Date.now() / 1000), id).run();
    if (!result.meta?.changes) return privateJson({ error: "ticket_not_found" }, 404);
    return privateJson({ ok: true, state: input.state });
  }

  return privateJson({ error: "not_found" }, 404);
}

async function metricsApi(request, env) {
  if (request.method !== "POST") return privateJson({ error: "method_not_allowed" }, 405);
  if (!env.DB) return privateJson({ error: "storage_not_configured" }, 503);
  if (env.METRIC_LIMITER) {
    const ip = request.headers.get("cf-connecting-ip") || "unknown";
    const allowed = await env.METRIC_LIMITER.limit({ key: ip });
    if (!allowed.success) return privateJson({ error: "rate_limited" }, 429);
  }
  const user = await sessionUser(request, env);
  if (!user) return privateJson({ error: "unauthorized" }, 401);
  const input = await readJson(request);
  if (!input || typeof input !== "object" || Array.isArray(input)) return privateJson({ error: "invalid_json" }, 400);
  const version = validText(input?.version, 32);
  const platform = input?.platform;
  if (!version || !/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version) || !METRIC_PLATFORMS.has(platform)) {
    return privateJson({ error: "invalid_event" }, 400);
  }
  if (input.features !== undefined && (!Array.isArray(input.features) || input.features.length > FEATURE_NAMES.size)) {
    return privateJson({ error: "invalid_features" }, 400);
  }
  if (input.errors !== undefined && (!Array.isArray(input.errors) || input.errors.length > ERROR_CODES.size)) {
    return privateJson({ error: "invalid_errors" }, 400);
  }
  for (const event of input.features || []) {
    if (!FEATURE_NAMES.has(event?.name) || !Number.isSafeInteger(event.count) || event.count < 1 || event.count > 20000) {
      return privateJson({ error: "invalid_feature_event" }, 400);
    }
  }
  for (const event of input.errors || []) {
    if (!ERROR_CODES.has(event?.code) || !Number.isSafeInteger(event.count) || event.count < 1 || event.count > 100) {
      return privateJson({ error: "invalid_error_event" }, 400);
    }
  }
  const day = new Date().toISOString().slice(0, 10);
  const nowIso = new Date().toISOString();
  const now = Math.floor(Date.now() / 1000);
  const account = await env.DB.prepare(
    "SELECT blocked, ignore_errors, last_event_at FROM users WHERE github_id = ?",
  ).bind(user.github_id).first();
  if (!account || account.blocked) return privateJson({ error: "account_blocked" }, 403);
  if (now - Number(account.last_event_at || 0) < 5) return privateJson({ error: "rate_limited" }, 429);
  const userUpdate = await env.DB.prepare(
    "UPDATE users SET last_seen = ?, last_event_at = ? WHERE github_id = ? AND blocked = 0",
  ).bind(nowIso, now, user.github_id).run();
  if (!userUpdate.meta?.changes) return privateJson({ error: "account_blocked" }, 403);

  const daily = await env.DB.prepare(
    "INSERT OR IGNORE INTO daily_activity (day, github_id, version, platform) VALUES (?, ?, ?, ?)",
  ).bind(day, user.github_id, version, platform).run();
  if (daily.meta?.changes) {
    await env.DB.batch([
      env.DB.prepare("UPDATE users SET launches = launches + 1, last_metric_day = ? WHERE github_id = ?").bind(day, user.github_id),
      env.DB.prepare("INSERT INTO version_metrics (day, version, platform, launches) VALUES (?, ?, ?, 1) ON CONFLICT(day, version, platform) DO UPDATE SET launches = launches + 1").bind(day, version, platform),
    ]);
  }

  if (input.features?.length) {
    await env.DB.batch(input.features.map((event) => env.DB.prepare(
      "INSERT INTO feature_usage (day, github_id, feature, events) VALUES (?, ?, ?, MIN(?, 20000)) ON CONFLICT(day, github_id, feature) DO UPDATE SET events = MIN(events + excluded.events, 20000)",
    ).bind(day, user.github_id, event.name, event.count)));
  }

  if (!account.ignore_errors && input.errors?.length) {
    await env.DB.batch(input.errors.map((event) => env.DB.prepare(
      "INSERT INTO error_reports (day, github_id, login, version, platform, code, occurrences, created_at) VALUES (?, ?, ?, ?, ?, ?, MIN(?, 100), ?) ON CONFLICT(day, github_id, code) DO UPDATE SET occurrences = MIN(occurrences + excluded.occurrences, 100), created_at = excluded.created_at, state = CASE WHEN state = 'resolved' THEN 'new' ELSE state END",
    ).bind(day, user.github_id, user.login, version, platform, event.code, event.count, now)));
  }

  return privateJson({ ok: true }, 202);
}

function first(...values) {
  return values.find((value) => value !== undefined && value !== null);
}

function number(...values) {
  const value = first(...values);
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string") {
    const parsed = Number(value.replace(/\s/g, "").replace(",", "."));
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

async function notificationReactionSummary(env, notificationIds, viewerId) {
  if (!notificationIds.length) return new Map();
  const placeholders = notificationIds.map(() => "?").join(",");
  const rows = await env.DB.prepare(
    `SELECT notification_id, reaction, COUNT(*) AS count,
      MAX(CASE WHEN github_id = ? THEN 1 ELSE 0 END) AS mine
      FROM notification_reactions WHERE notification_id IN (${placeholders})
      GROUP BY notification_id, reaction ORDER BY reaction`,
  ).bind(viewerId || "", ...notificationIds).all();
  const result = new Map();
  for (const row of rows.results || []) {
    const id = Number(row.notification_id);
    const entries = result.get(id) || [];
    entries.push({ reaction: row.reaction, count: Number(row.count), mine: Boolean(row.mine) });
    result.set(id, entries);
  }
  return result;
}

function text(...values) {
  const value = first(...values);
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function listFrom(payload) {
  if (Array.isArray(payload)) return payload;
  for (const key of ["items", "data", "donations", "donators", "donors", "results"])
    if (Array.isArray(payload?.[key])) return payload[key];
  return [];
}

function cleanGoal(payload) {
  const goal = payload?.goal ?? payload?.data ?? payload;
  const current = number(goal?.currentAmount);
  const target = number(goal?.goalAmount);
  const percent = number(goal?.progressPercent, current !== null && target > 0 ? current / target * 100 : null);
  return {
    title: text(goal?.title, goal?.name, goal?.description) ?? "Цель сбора",
    currency: text(goal?.currency, goal?.currencyCode) ?? "RUB",
    current,
    target,
    percent: percent === null ? null : Math.max(0, Math.min(100, percent)),
  };
}

function cleanTop(payload) {
  const totals = new Map();
  for (const item of listFrom(payload)) {
    const name = text(item?.username) ?? "Аноним";
    const amount = number(item?.totalAmountInRub) ?? 0;
    if (amount >= 0) totals.set(name, (totals.get(name) ?? 0) + amount);
  }
  return [...totals].map(([name, amount]) => ({ name, amount }))
    .sort((a, b) => b.amount - a.amount)
    .slice(0, 20);
}

async function upstream(path, token) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), TIMEOUT_MS);
  try {
    const response = await fetch(`${API_BASE}${path}`, {
      headers: { Authorization: `Bearer ${token}`, Accept: "application/json" },
      signal: controller.signal,
    });
    if (!response.ok) return response.status === 404 ? null : Promise.reject(new Error(`DonateX HTTP ${response.status}`));
    return response.json();
  } finally { clearTimeout(timer); }
}

export default {
  async fetch(request, env, ctx) {
    if (request.method === "OPTIONS") {
      return new Response(null, {
        status: 204,
        headers: {
          "access-control-allow-origin": "*",
          "access-control-allow-methods": "GET, POST, PATCH, DELETE, OPTIONS",
          "access-control-allow-headers": "authorization, content-type",
        },
      });
    }
    const url = new URL(request.url);
    if (url.pathname === "/api/auth/session") return authApi(request, env);
    if (url.pathname.startsWith("/api/media/")) {
      const result = await postMediaApi(request, env, url);
      return result || privateJson({ error: "not_found" }, 404);
    }
    if (url.pathname === "/api/tickets" || url.pathname.startsWith("/api/tickets/") ||
        url.pathname === "/api/admin/tickets" || url.pathname.startsWith("/api/admin/tickets/")) {
      const result = await ticketApi(request, env, url);
      return result || privateJson({ error: "not_found" }, 404);
    }
    if (url.pathname === "/api/notifications" || url.pathname.startsWith("/api/notifications/") || url.pathname.startsWith("/api/admin/")) {
      const result = await notificationApi(request, env, url);
      return result || privateJson({ error: "not_found" }, 404);
    }
    if (url.pathname === "/api/metrics") return metricsApi(request, env);
    if (request.method !== "GET") return json({ error: "method_not_allowed" }, 405);
    if (url.pathname !== "/api/donate" && url.pathname !== "/donate") return json({ error: "not_found" }, 404);
    if (!env.DONATEX_TOKEN) return json({ error: "worker_not_configured" }, 503);

    const cache = caches.default;
    const cacheKey = new Request(`${url.origin}/api/donate`, { method: "GET" });
    const cached = await cache.match(cacheKey);
    if (cached) return cached;

    try {
      const [goal, donations] = await Promise.all([
        upstream("/v1/goals/current", env.DONATEX_TOKEN),
        upstream("/v1/top-donators?period=Month&count=10", env.DONATEX_TOKEN),
      ]);
      const body = JSON.stringify({
        goal: goal ? cleanGoal(goal) : null,
        top: cleanTop(donations),
        updatedAt: new Date().toISOString(),
      });
      const response = json(JSON.parse(body));
      ctx.waitUntil(cache.put(cacheKey, response.clone()));
      return response;
    } catch (error) {
      return json({ error: "upstream_unavailable" }, 502);
    }
  },
};
