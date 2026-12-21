const API_BASE = "https://donatex.gg/api";
const CACHE_TTL = 60;
const TIMEOUT_MS = 5000;
const NOTIFICATION_PAGE_MAX = 50;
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
      "access-control-allow-methods": "GET, OPTIONS",
      "access-control-allow-headers": "content-type",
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
    return privateJson({ user: { id: user.github_id, login: user.login } });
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
    const query = `SELECT id, title, summary, body, kind, href, pinned, created_at
      FROM notifications WHERE published = 1 AND archived = 0${whereCursor}
      ORDER BY id DESC LIMIT ?`;
    const stmt = env.DB.prepare(query);
    const result = whereCursor
      ? await stmt.bind(before, limit + 1).all()
      : await stmt.bind(limit + 1).all();
    const rows = result.results || [];
    const hasMore = rows.length > limit;
    const notifications = rows.slice(0, limit).map((row) => ({
      id: row.id,
      title: row.title,
      summary: row.summary,
      body: row.body,
      kind: row.kind,
      href: row.href,
      pinned: Boolean(row.pinned),
      createdAt: new Date(Number(row.created_at) * 1000).toISOString(),
    }));
    return privateJson({ notifications, hasMore });
  }

  if (!url.pathname.startsWith("/api/admin/")) return null;
  if (!adminAuthorized(request, env)) return privateJson({ error: "unauthorized" }, 401);
  if (url.pathname === "/api/admin/notifications" && request.method === "GET") {
    const result = await env.DB.prepare(
      "SELECT id, title, summary, body, kind, href, pinned, published, archived, created_at FROM notifications ORDER BY id DESC LIMIT 500",
    ).all();
    return privateJson({ notifications: result.results || [] });
  }

  if (url.pathname === "/api/admin/notifications" && request.method === "POST") {
    const input = await readJson(request);
    if (!input) return privateJson({ error: "invalid_json" }, 400);
    const title = validText(input.title, 120);
    const summary = validText(input.summary ?? "", 280, true);
    const body = validText(input.body, 16000);
    const href = validHref(input.href);
    const kind = ["note", "important", "release", "community"].includes(input.kind) ? input.kind : null;
    if (!title || summary === null || !body || href === undefined || !kind ||
        typeof input.pinned !== "boolean" || typeof input.published !== "boolean") {
      return privateJson({ error: "invalid_notification" }, 400);
    }
    const now = Math.floor(Date.now() / 1000);
    const result = await env.DB.prepare(
      "INSERT INTO notifications (title, summary, body, kind, href, pinned, published, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    ).bind(title, summary, body, kind, href, Number(input.pinned), Number(input.published), now, now).first();
    return privateJson({ id: result?.id }, 201);
  }

  const match = url.pathname.match(/^\/api\/admin\/notifications\/(\d+)$/);
  if (match && ["PATCH", "DELETE"].includes(request.method)) {
    const id = Number(match[1]);
    if (!Number.isSafeInteger(id) || id < 1) return privateJson({ error: "invalid_id" }, 400);
    if (request.method === "DELETE") {
      await env.DB.prepare("UPDATE notifications SET archived = 1, updated_at = ? WHERE id = ?")
        .bind(Math.floor(Date.now() / 1000), id).run();
      return privateJson({ ok: true });
    }
    const input = await readJson(request);
    if (!input) return privateJson({ error: "invalid_json" }, 400);
    const title = validText(input.title, 120);
    const summary = validText(input.summary ?? "", 280, true);
    const body = validText(input.body, 16000);
    const href = validHref(input.href);
    const kind = ["note", "important", "release", "community"].includes(input.kind) ? input.kind : null;
    if (!title || summary === null || !body || href === undefined || !kind ||
        typeof input.pinned !== "boolean" || typeof input.published !== "boolean") {
      return privateJson({ error: "invalid_notification" }, 400);
    }
    await env.DB.prepare(
      "UPDATE notifications SET title = ?, summary = ?, body = ?, kind = ?, href = ?, pinned = ?, published = ?, updated_at = ? WHERE id = ?",
    ).bind(title, summary, body, kind, href, Number(input.pinned), Number(input.published), Math.floor(Date.now() / 1000), id).run();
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
    if (url.pathname === "/api/notifications" || url.pathname.startsWith("/api/admin/")) {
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
