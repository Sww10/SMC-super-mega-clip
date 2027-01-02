// The small server of SMC: themes people share, and letters to the developer with their answers.
// A Cloudflare Worker with one D1 database; see README.md. No secret is in this file:
//   DISCORD  the webhook where letters arrive       ADMIN  a long random word that signs the developer's links
// What it knows about people: what they wrote, and a scrambled form of their address that keeps one person from
// voting or writing a thousand times. Nothing else.

const MAX_BODY = 2_500_000;
const HOUR = 3600, DAY = 24 * HOUR;
const ID = /^[A-Z2-9]{4}-[A-Z2-9]{4}$/;
const VOTER = /^[0-9a-f]{16,40}$/;
const THEME = /^SMC1;([^;]{1,60});([^;]{0,60});([0-9A-F]{6}(?:-[0-9A-F]{6}){12,39});(\d{1,3});((?:[0-9A-F]{6}(?:-[0-9A-F]{6}){0,9})?)(?:;(\d{1,3});((?:[0-9A-F]{6}(?:-[0-9A-F]{6}){0,9})?))?$/;
const KINDS = [["🔴", "مشكلة", 0xef4444], ["💡", "فكرة", 0xfbbf24], ["💬", "رسالة", 0x38bdf8]];
// So many themes one person may have out there at once.
const MOST_THEMES = 5;
const STARS = [["👎 ما أعجبه", 0xef4444], ["😐 عادي", 0xfbbf24], ["👍 أعجبه", 0x22c55e]];
const GREEN = 0x22c55e;

class No extends Error {
  constructor(status, why) { super(why); this.status = status; }
}

const now = () => Math.floor(Date.now() / 1000);
const text = (v, most) => (typeof v === "string" ? v : "").replace(/[\u0000-\u0008\u000b-\u001f‪-‮⁦-⁩]/g, "").trim().slice(0, most);
const json = (v, status = 200, more = {}) => new Response(JSON.stringify(v), {
  status, headers: { "content-type": "application/json; charset=utf-8", "x-content-type-options": "nosniff", ...more },
});
const html = t => String(t).replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);

async function sign(env, what) {
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(env.ADMIN), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const sum = new Uint8Array(await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(what)));
  return [...sum.slice(0, 16)].map(b => b.toString(16).padStart(2, "0")).join("");
}

function same(a, b) {
  let d = a.length ^ b.length;
  for (let i = 0; i < a.length; i++) d |= a.charCodeAt(i) ^ b.charCodeAt(i % (b.length || 1));
  return d === 0;
}

const person = (req, env) => sign(env, "ip " + (req.headers.get("cf-connecting-ip") || "local"));

// At most `most` of these within `span` seconds.
async function limit(env, what, most, span) {
  const slot = Math.floor(now() / span);
  const row = await env.DB.prepare(
    "INSERT INTO hits (what, slot, n, until) VALUES (?, ?, 1, ?) ON CONFLICT (what, slot) DO UPDATE SET n = n + 1 RETURNING n",
  ).bind(what, slot, (slot + 1) * span).first();
  if (row.n > most) throw new No(429, "That was a lot at once. Please try again later");
}

async function body(req) {
  if (Number(req.headers.get("content-length")) > MAX_BODY) throw new No(413, "Too big");
  const t = await req.text();
  if (t.length > MAX_BODY) throw new No(413, "Too big");
  try {
    const v = JSON.parse(t);
    if (v && typeof v === "object" && !Array.isArray(v)) return v;
  } catch { /* below */ }
  throw new No(400, "Not understood");
}

// ------------------------------------------------------------------------------------------------ Discord

const button = (label, url) => ({ type: 2, style: 5, label, url });

async function card(env, embed, buttons, picture) {
  if (!env.DISCORD) return null;
  const message = {
    username: "SMC", allowed_mentions: { parse: [] }, embeds: [embed],
    ...(buttons.length ? { components: [{ type: 1, components: buttons }] } : {}),
  };
  const form = new FormData();
  if (picture) {
    embed.image = { url: "attachment://theme.png" };
    form.append("files[0]", new Blob([picture], { type: "image/png" }), "theme.png");
  }
  form.append("payload_json", JSON.stringify(message));
  const a = await fetch(`${env.DISCORD}?wait=true&with_components=true`, { method: "POST", body: form });
  if (!a.ok) throw new No(502, "The developer's mailbox does not answer");
  return (await a.json()).id ?? null;
}

// The card turns green once it is dealt with, so nothing is answered twice or forgotten.
async function done(env, message, state, color) {
  if (!env.DISCORD || !message) return;
  const at = `${env.DISCORD}/messages/${message}`;
  const old = await fetch(at).then(r => (r.ok ? r.json() : null)).catch(() => null);
  if (!old?.embeds?.[0]) return;
  const e = old.embeds[0];
  e.color = color;
  e.author = { name: state };
  if (e.image) e.image = { url: "attachment://theme.png" };
  await fetch(`${at}?with_components=true`, {
    method: "PATCH", headers: { "content-type": "application/json" },
    body: JSON.stringify({ embeds: [e], components: old.components, allowed_mentions: { parse: [] } }),
  }).catch(() => null);
}

const allLink = async (env, url) => `${url.origin}/all?k=${await sign(env, "page all")}`;
const link = async (env, url, id) => `${url.origin}/a/${id}?k=${await sign(env, "page " + id)}`;

// ------------------------------------------------------------------------------------------------ the app

const block = (t, most) => "```\n" + t.slice(0, most).replaceAll("```", "'''") + "\n```";

// What they wrote stands alone and big on top; everything about the PC is sorted below it.
function letterCard({ id, kind, said, contact, after, details, version }) {
  const [sign_, name, color] = KINDS[kind], t = now();
  const of = n => details.find(d => d[0] === n)?.[1];
  const list = rows => rows.filter(r => of(r[1])).map(([label, key]) => `**${label}:** ${of(key)}`).join("\n").slice(0, 1000);
  const fields = [
    ["🕐 متى", `<t:${t}:F>\n<t:${t}:R>`, true],
    ["🎮 وقتها كان", list([["يلعب", "Playing"], ["المسجّل", "Recorder"], ["SMC شغال من", "Open for"]]), true],
    ["👤 للتواصل", contact, true],
    ["↩️ تكملة للرسالة", after && `\`${after}\``, true],
    ["🖥️ جهازه", list([["ويندوز", "Windows"], ["كرت الشاشة", "Graphics card"], ["المعالج", "Processor"], ["الذاكرة", "Memory"], ["الشاشات", "Screens"], ["المساحة", "Free space"]]), false],
    ["🎬 إعدادات التسجيل", list([["الجودة", "Quality"], ["يصوّر", "Records"], ["المحرّك", "Engine"]]), false],
    ["⚠️ آخر الأخطاء", of("Last problems") && block(of("Last problems"), 900), false],
    ["💥 آخر انهيار", of("Last crash") && block(of("Last crash"), 900), false],
  ].filter(f => f[1]).map(([name, value, inline]) => ({ name, value, inline }));
  return {
    author: { name: "وصلتك رسالة من داخل البرنامج" }, title: `${sign_}  ${name}`, color,
    description: `### رسالته\n>>> ${said.slice(0, 1900)}`, fields, footer: { text: `SMC ${version}  •  ${id}` }, timestamp: new Date().toISOString(),
  };
}

async function letter(req, env, url) {
  const b = await body(req);
  const said = text(b.text, 2000);
  if (!ID.test(b.id) || said.length < 5) throw new No(400, "Not understood");
  const who = await person(req, env);
  await limit(env, "letter " + who, 10, HOUR);
  await limit(env, "letter all", 400, DAY);
  const kind = Number.isInteger(b.kind) && Object.hasOwn(KINDS, b.kind) ? b.kind : 2;
  const details = (Array.isArray(b.details) ? b.details : []).slice(0, 20)
    .map(d => [text(d?.[0], 40), text(d?.[1], 1500)]).filter(d => d[0] && d[1]);
  const contact = text(b.contact, 100), version = text(b.version, 30);
  const after = ID.test(b.after) ? b.after : "";
  const fresh = await env.DB.prepare(
    "INSERT INTO letters (id, kind, text, contact, after, details, version, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
  ).bind(b.id, kind, said, contact, after, JSON.stringify(details), version, now()).run();
  if (!fresh.meta.changes) return json({ ok: true }); // sent twice
  const embed = letterCard({ id: b.id, kind, said, contact, after, details, version });
  try {
    const m = await card(env, embed, [button("✍️ رد عليه", await link(env, url, b.id)), button("📋 كل الرسائل", await allLink(env, url))]);
    if (m) await env.DB.prepare("UPDATE letters SET message = ? WHERE id = ?").bind(m, b.id).run();
  } catch (e) {
    await env.DB.prepare("DELETE FROM letters WHERE id = ?").bind(b.id).run(); // so that a second try counts
    throw e;
  }
  return json({ ok: true });
}

async function rating(req, env) {
  const b = await body(req);
  if (!Number.isInteger(b.stars) || !Object.hasOwn(STARS, b.stars)) throw new No(400, "Not understood");
  await limit(env, "rating " + await person(req, env), 3, DAY);
  await limit(env, "rating all", 300, DAY);
  const [title, color] = STARS[b.stars];
  await card(env, { title, color, footer: { text: `SMC ${text(b.version, 30)}` }, timestamp: new Date().toISOString() }, []);
  return json({ ok: true });
}

async function answers(url, env) {
  const ids = (url.searchParams.get("ids") || "").split(",").filter(i => ID.test(i)).slice(0, 20);
  if (!ids.length) return json({ answers: {} });
  const these = `IN (${ids.map((_, i) => "?" + (i + 1))})`;
  const rows = await env.DB.prepare(
    `SELECT id, answer FROM letters WHERE answer <> '' AND id ${these} UNION ALL SELECT id, news FROM themes WHERE news <> '' AND id ${these}`,
  ).bind(...ids).all();
  return json({ answers: Object.fromEntries(rows.results.map(r => [r.id, r.answer])) }, 200, { "cache-control": "no-store" });
}

async function themes(env) {
  const rows = await env.DB.prepare("SELECT id, code, at, sum, votes FROM themes WHERE state = 1 ORDER BY at DESC LIMIT 500").all();
  return json({ themes: rows.results }, 200, { "cache-control": "public, max-age=60" });
}

// Published at once; the developer hears of it and can hide it. The same number again, from the same hand, changes it.
async function publish(req, env, url) {
  const b = await body(req);
  const code = text(b.code, 700);
  const m = THEME.exec(code);
  if (!m || !ID.test(b.id) || !VOTER.test(b.voter)) throw new No(400, "Not understood");
  const [, name, by, colors] = m, look_ = colors + m[5] + (m[7] ?? "");
  if (!name.trim() || /https?:|www\.|discord\.gg|\.(com|net|gg|ru)\b/i.test(`${name} ${by}`)) throw new No(400, "Give it a name without a link in it");
  await limit(env, "theme " + await person(req, env), 20, DAY);
  await limit(env, "theme all", 300, DAY);
  const old = await env.DB.prepare("SELECT owner, state FROM themes WHERE id = ?").bind(b.id).first();
  if (old && old.owner !== b.voter) throw new No(409, "Please try it once more");
  if (old?.state === -1) throw new No(403, "The developer took this one out of the list");
  if (await env.DB.prepare("SELECT 1 FROM themes WHERE colors = ? AND state >= 0 AND id <> ?").bind(look_, b.id).first()) {
    throw new No(409, "This theme is in the community already");
  }
  if (!old) {
    const { n } = await env.DB.prepare("SELECT COUNT(*) AS n FROM themes WHERE owner = ? AND state >= 0").bind(b.voter).first();
    if (n >= MOST_THEMES) throw new No(409, `You have ${MOST_THEMES} themes out there. Remove one of them first`);
  }
  let picture = null;
  if (typeof b.picture === "string" && b.picture.length < 2_000_000) {
    try { picture = Uint8Array.from(atob(b.picture), c => c.charCodeAt(0)); } catch { /* it goes without */ }
    if (picture && !(picture[0] === 0x89 && picture[1] === 0x50 && picture[2] === 0x4e && picture[3] === 0x47)) picture = null;
  }
  const saved = await env.DB.prepare(
    "INSERT INTO themes (id, code, colors, owner, at, state) VALUES (?1, ?2, ?3, ?4, ?5, 1) ON CONFLICT (id) DO UPDATE SET code = ?2, colors = ?3 WHERE owner = ?4"
  ).bind(b.id, code, look_, b.voter, now()).run();
  if (!saved.meta.changes) throw new No(409, "Please try it once more");
  const t = now();
  const embed = {
    author: { name: old ? "ثيم في الكميونتي تغيّر" : "ثيم جديد في الكميونتي" }, title: `🎨  ${name}`, color: parseInt(colors.split("-")[8], 16),
    description: `من **${(by || "بدون اسم").replace(/[*_~|`]/g, "")}**\nطالع الحين عند الجميع. إذا ما يصلح اضغط الزر وأخفه.`,
    fields: [{ name: "🕐 متى", value: `<t:${t}:F> · <t:${t}:R>`, inline: false }],
    footer: { text: `SMC ${text(b.version, 30)}  •  ${b.id}` }, timestamp: new Date().toISOString(),
  };
  // It is there already; a mailbox that does not answer changes nothing about that.
  const at = await card(env, embed, [button("👀 شوفه أو أخفه", await link(env, url, b.id)), button("📋 كل الثيمات", await allLink(env, url))], picture).catch(() => null);
  if (at) await env.DB.prepare("UPDATE themes SET message = ? WHERE id = ?").bind(at, b.id).run();
  return json({ ok: true, id: b.id });
}

// Its maker does not want it there any longer.
async function takeBack(req, env, id) {
  const b = await body(req);
  if (!ID.test(id) || !VOTER.test(b.voter)) throw new No(400, "Not understood");
  await limit(env, "back " + await person(req, env), 40, DAY);
  const t = await env.DB.prepare("SELECT owner, state, message FROM themes WHERE id = ?").bind(id).first();
  if (!t) return json({ ok: true });
  if (t.owner !== b.voter) throw new No(403, "This one is not yours");
  if (t.state >= 0) {
    await env.DB.batch([env.DB.prepare("DELETE FROM votes WHERE theme = ?").bind(id), env.DB.prepare("DELETE FROM themes WHERE id = ?").bind(id)]);
    await done(env, t.message, "صاحبه سحبه", 0x6b7280);
  }
  return json({ ok: true });
}

async function vote(req, env, id) {
  const b = await body(req);
  if (!ID.test(id) || !VOTER.test(b.voter) || !Number.isInteger(b.score) || b.score < 1 || b.score > 10) throw new No(400, "Not understood");
  const who = await person(req, env);
  await limit(env, "vote " + who, 120, HOUR);
  const t = await env.DB.prepare("SELECT owner FROM themes WHERE id = ? AND state = 1").bind(id).first();
  if (!t) throw new No(404, "This theme is not there any more");
  if (t.owner === b.voter) throw new No(403, "This one is yours: others give the score");
  const had = await env.DB.prepare("SELECT 1 FROM votes WHERE theme = ? AND voter = ?").bind(id, b.voter).first();
  if (!had) {
    // A family may sit behind one address, a crowd does not.
    const { n } = await env.DB.prepare("SELECT COUNT(*) AS n FROM votes WHERE theme = ? AND who = ?").bind(id, who).first();
    if (n >= 4) throw new No(429, "There are enough ratings from your network");
  }
  const [, , row] = await env.DB.batch([
    env.DB.prepare("INSERT INTO votes (theme, voter, who, score) VALUES (?, ?, ?, ?) ON CONFLICT (theme, voter) DO UPDATE SET score = excluded.score")
      .bind(id, b.voter, who, b.score),
    env.DB.prepare("UPDATE themes SET sum = (SELECT SUM(score) FROM votes WHERE theme = ?1), votes = (SELECT COUNT(*) FROM votes WHERE theme = ?1) WHERE id = ?1").bind(id),
    env.DB.prepare("SELECT sum, votes FROM themes WHERE id = ?").bind(id),
  ]);
  return json(row.results[0]);
}

// ------------------------------------------------------------------------------------------------ the developer

const STYLE = `*{box-sizing:border-box;margin:0}body{font:16px/1.7 system-ui,"Segoe UI",sans-serif;background:linear-gradient(160deg,#0f1219,#2a2629 60%,#423331) fixed;color:#ead4d6;min-height:100vh;padding:20px}
main{max-width:640px;margin:auto;display:grid;gap:14px}.c{background:#2f2e2fcc;border:1px solid #524944;border-radius:18px;padding:20px}h1{font-size:22px}small,.q{color:#bcb9b8;font-size:13px}
p.t{white-space:pre-wrap;overflow-wrap:anywhere;font-size:17px}textarea{width:100%;min-height:150px;font:inherit;color:inherit;background:#0f1219;border:1px solid #6d635c;border-radius:12px;padding:12px;resize:vertical}
textarea:focus{outline:2px solid #f8b97b}button,a.b{display:inline-block;font:inherit;font-weight:700;border:0;border-radius:12px;padding:11px 24px;background:#f8b97b;color:#2a1a0c;cursor:pointer;text-decoration:none}button.s{background:#524944;color:#ead4d6}
pre{direction:ltr;text-align:left;white-space:pre-wrap;overflow-wrap:anywhere;font-size:12px;color:#bcb9b8}.row{display:flex;gap:10px;flex-wrap:wrap;margin-top:12px}.ok{border-color:#5f8a3a;color:#cfe8b8}a{color:#f8b97b}
.l{display:block;text-decoration:none;color:inherit;border-top:1px solid #524944;padding:12px 0}.l:first-of-type{border:0}.tag{float:left;font-size:12px;border-radius:9px;padding:2px 10px;background:#524944}.tag.n{background:#f8b97b;color:#2a1a0c}`;

const page = (title, inside, status = 200) => new Response(
  `<!doctype html><html lang="ar" dir="rtl"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>${html(title)}</title><style>${STYLE}</style><main>${inside}</main></html>`,
  { status, headers: {
    "content-type": "text/html; charset=utf-8", "cache-control": "no-store", "referrer-policy": "no-referrer", "x-content-type-options": "nosniff",
    "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
  } });

const when = t => new Date(t * 1000).toLocaleString("ar", { dateStyle: "medium", timeStyle: "short", timeZone: "Asia/Riyadh", numberingSystem: "latn", calendar: "gregory" });

// A theme as a small window in its own colours.
function look(code) {
  const m = THEME.exec(code);
  if (!m) return "";
  const [, , , colors, angle, run, sideAngle, sideRun] = m;
  const c = colors.split("-").map(x => "#" + x);
  const fill = (id, list, deg, one) => {
    const s = list ? list.split("-").map(x => "#" + x) : [one, one];
    const stops = s.map((x, i) => `<stop offset="${i / Math.max(1, s.length - 1)}" stop-color="${x}"/>`).join("");
    return `<linearGradient id="${id}" gradientTransform="rotate(${Number(deg || 180) - 90} .5 .5)">${stops}</linearGradient>`;
  };
  const r = (x, y, w, h, f, o = 1, e = 8) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${e}" fill="${f}" opacity="${o}"/>`;
  return `<svg viewBox="0 0 600 300" width="100%" style="border-radius:14px;display:block"><defs>${fill("p", run, angle, c[0])}${fill("s", sideRun, sideAngle, c[1])}</defs>
${r(0, 0, 600, 300, "url(#p)", 1, 0)}${r(0, 0, 170, 300, "url(#s)", 1, 0)}${r(20, 24, 80, 12, c[13])}${r(20, 64, 130, 26, c[11])}${r(20, 102, 110, 10, c[14], .7)}${r(20, 126, 120, 10, c[14], .7)}
${r(194, 22, 150, 34, c[8])}${r(356, 22, 110, 34, c[12])}${[194, 326, 458].map(x => r(x, 78, 120, 92, c[3]) + r(x + 10, 144, 70, 8, c[13]) + r(x + 10, 157, 46, 6, c[14])).join("")}${r(194, 186, 384, 92, c[2])}${r(210, 204, 190, 10, c[13])}${r(210, 226, 260, 8, c[14])}${r(210, 246, 90, 20, c[8])}</svg>`;
}

async function open(env, id) {
  const l = await env.DB.prepare("SELECT * FROM letters WHERE id = ?").bind(id).first();
  return l ? { l } : { t: await env.DB.prepare("SELECT * FROM themes WHERE id = ?").bind(id).first() };
}

async function show(env, url, id, k, said = "") {
  const { l, t } = await open(env, id);
  const all = `<a href="/all?k=${await sign(env, "page all")}">← كل الرسائل والثيمات</a>`;
  const note = said ? `<div class="c ok">${html(said)}</div>` : "";
  if (!l && !t) return page("غير موجود", `<div class="c">هذا انحذف أو ما عاد موجود.</div>${all}`, 404);
  const form = inner => `<form class="c" method="post" action="/a/${id}"><input type="hidden" name="k" value="${html(k)}">${inner}</form>`;
  if (t) {
    const [, name, by] = t.code.split(";");
    const state = ["ينتظر موافقتك", "منشور للكل"][t.state] ?? "مخفي";
    return page(name, `${note}<div class="c"><h1>🎨 ${html(name)}</h1><small>من ${html(by || "بدون اسم")} · ${when(t.at)} · ${state}${t.votes ? ` · ${(t.sum / t.votes).toFixed(1)}/10 من ${t.votes}` : ""}</small></div>
<div class="c">${look(t.code)}</div>${form(`<div class="row" style="margin:0">${t.state === 1 ? `<button class="s" name="do" value="hide">أخفه عن الكل</button>` : `<button name="do" value="publish">✅ انشره للكل</button>${t.state === 0 ? `<button class="s" name="do" value="hide">لا، أخفه</button>` : ""}`}</div><p class="q" style="margin-top:10px">المنشور يطلع في صفحة الثيمات عند الجميع. إذا أخفيته يختفي من عندهم، وصاحبه ما يقدر يرجعه.</p>`)}${all}`);
  }
  const [s, name] = KINDS[l.kind];
  const details = JSON.parse(l.details);
  const before = l.after ? await env.DB.prepare("SELECT * FROM letters WHERE id = ?").bind(l.after).first() : null;
  return page(name, `${note}${before ? `<div class="c"><small>قبلها قال:</small><p class="t" style="font-size:15px">${html(before.text)}</p>${before.answer ? `<small>ورديت عليه:</small><p class="t" style="font-size:15px">${html(before.answer)}</p>` : ""}</div>` : ""}
<div class="c"><small>${s} ${name} · ${when(l.at)} · SMC ${html(l.version)}</small><p class="t" dir="auto" style="margin-top:8px">${html(l.text)}</p>${l.contact ? `<p class="q" style="margin-top:10px">للتواصل: ${html(l.contact)}</p>` : ""}</div>
${form(`<label for="x"><b>ردّك</b> <small>يوصله داخل البرنامج</small></label><textarea id="x" name="answer" dir="auto" maxlength="3000" required autofocus placeholder="اكتب هنا…">${html(l.answer)}</textarea><div class="row"><button name="do" value="answer">${l.answer ? "عدّل الرد" : "أرسل الرد"}</button></div>`)}
${details.length ? `<details class="c"><summary>تفاصيل جهازه</summary><pre>${html(details.map(d => d.join(": ")).join("\n"))}</pre></details>` : ""}${all}`);
}

async function act(env, id, form) {
  const { l, t } = await open(env, id);
  const what = form.get("do");
  if (l && what === "answer") {
    const answer = text(form.get("answer"), 3000);
    if (!answer) return "الرد فاضي.";
    await env.DB.prepare("UPDATE letters SET answer = ? WHERE id = ?").bind(answer, id).run();
    await done(env, l.message, "✅ انرد عليه", GREEN);
    return "وصل ردّك. بيشوفه داخل البرنامج.";
  }
  if (t && (what === "publish" || what === "hide")) {
    const on = what === "publish";
    const name = t.code.split(";")[1];
    const news = on ? `"${name}" is back in Community themes 🎨\nثيمك رجع عند الجميع في صفحة الثيمات.` : "";
    // Its maker hears of it the way letters are answered.
    await env.DB.prepare("UPDATE themes SET at = CASE WHEN ?1 = 1 AND state = 0 THEN ?2 ELSE at END, state = ?1, news = ?3 WHERE id = ?4")
      .bind(on ? 1 : -1, now(), news, id).run();
    await done(env, t.message, on ? "✅ منشور للكل" : "🚫 مخفي", on ? GREEN : 0x6b7280);
    return on ? "انتشر. يطلع عند الجميع خلال دقيقة." : "صار مخفي.";
  }
  return "ما فهمت الطلب.";
}

async function everything(env) {
  const [letters, looks] = await env.DB.batch([
    env.DB.prepare("SELECT id, kind, text, at, answer FROM letters ORDER BY answer <> '', at DESC LIMIT 100"),
    env.DB.prepare("SELECT id, code, at, state, sum, votes FROM themes ORDER BY state <> 0, at DESC LIMIT 200"),
  ]);
  const row = async (id, title, small, tag, fresh) =>
    `<a class="l" href="/a/${id}?k=${await sign(env, "page " + id)}"><span class="tag${fresh ? " n" : ""}">${tag}</span><b>${html(title)}</b><br><small>${small}</small></a>`;
  const a = await Promise.all(letters.results.map(l => row(l.id, l.text.slice(0, 90), `${KINDS[l.kind][0]} ${KINDS[l.kind][1]} · ${when(l.at)}`, l.answer ? "انرد عليه" : "ينتظر ردك", !l.answer)));
  const b = await Promise.all(looks.results.map(t => {
    const [, name, by] = t.code.split(";");
    return row(t.id, name, `من ${html(by || "بدون اسم")} · ${t.votes ? `${(t.sum / t.votes).toFixed(1)}/10 من ${t.votes}` : "بدون تقييم"}`, ["ينتظر", "منشور"][t.state] ?? "مخفي", t.state === 0);
  }));
  return page("SMC", `<h1>SMC</h1><div class="c"><h1>الرسائل</h1>${a.join("") || "<small>ما فيه شي.</small>"}</div><div class="c"><h1>الثيمات</h1>${b.join("") || "<small>ما فيه شي.</small>"}</div>`);
}

async function developer(req, env, url, id) {
  const form = req.method === "POST" ? await req.formData() : null;
  const k = String((form ?? url.searchParams).get("k") ?? "");
  if (!same(k, await sign(env, "page " + id))) return page("SMC", `<div class="c">الرابط ناقص. افتحه من زر الرسالة في ديسكورد.</div>`, 403);
  if (id === "all") return everything(env);
  return show(env, url, id, k, form ? await act(env, id, form) : "");
}

async function route(req, env) {
  const url = new URL(req.url), at = url.pathname, get = req.method === "GET", post = req.method === "POST";
  if (!env.ADMIN || env.ADMIN.length < 20) throw new No(503, "The server is not set up yet");
  if (get && at === "/v1/themes") return themes(env);
  if (post && at === "/v1/themes") return publish(req, env, url);
  if (get && at === "/v1/answers") return answers(url, env);
  if (post && at === "/v1/letters") return letter(req, env, url);
  if (post && at === "/v1/rating") return rating(req, env);
  const v = /^\/v1\/themes\/([^/]+)\/vote$/.exec(at);
  if (post && v) return vote(req, env, v[1]);
  const back = /^\/v1\/themes\/([^/]+)\/remove$/.exec(at);
  if (post && back) return takeBack(req, env, back[1]);
  const a = /^\/a\/([^/]+)$/.exec(at);
  if ((get || post) && a && ID.test(a[1])) return developer(req, env, url, a[1]);
  if (get && at === "/all") return developer(req, env, url, "all");
  throw new No(404, "Nothing here");
}

export default {
  async fetch(req, env) {
    try {
      return await route(req, env);
    } catch (e) {
      if (!(e instanceof No)) console.error(e);
      return json({ error: e instanceof No ? e.message : "Something went wrong here" }, e.status ?? 500);
    }
  },
  // Once a day: what is only there to count goes away, and old letters too.
  async scheduled(_, env) {
    await env.DB.batch([
      env.DB.prepare("DELETE FROM hits WHERE until < ?").bind(now()),
      env.DB.prepare("DELETE FROM letters WHERE at < ?").bind(now() - 180 * DAY),
    ]);
  },
};
