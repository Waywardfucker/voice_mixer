const API_BASE = "https://donatex.gg/api";
const CACHE_TTL = 60;
const TIMEOUT_MS = 5000;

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
          "access-control-allow-methods": "GET, OPTIONS",
          "access-control-allow-headers": "content-type",
        },
      });
    }
    if (request.method !== "GET") return json({ error: "method_not_allowed" }, 405);
    const url = new URL(request.url);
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
