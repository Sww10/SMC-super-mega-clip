// node test.mjs   while `npx wrangler dev --port 8799` runs with DISCORD=http://127.0.0.1:8798/hook in .dev.vars
import http from "node:http";
import assert from "node:assert/strict";

const at = "http://127.0.0.1:8799", cards = [];
const discord = http.createServer(async (req, res) => {
  const parts = []; for await (const p of req) parts.push(p);
  const raw = Buffer.concat(parts).toString("latin1");
  const utf = Buffer.concat(parts).toString("utf8");
  res.setHeader("content-type", "application/json");
  if (req.method === "POST") {
    const message = JSON.parse(/name="payload_json"\r\n\r\n([\s\S]*?)\r\n--/.exec(utf)[1]);
    cards.push({ ...message, id: String(cards.length), png: raw.includes("\x89PNG"), url: req.url });
    return res.end(JSON.stringify({ id: cards.at(-1).id }));
  }
  const c = cards[Number(req.url.match(/messages\/(\d+)/)[1])];
  if (req.method === "PATCH") Object.assign(c, JSON.parse(utf));
  res.end(JSON.stringify(c));
}).listen(8798);

const call = async (path, body) => {
  const a = await fetch(at + path, body ? { method: "POST", body: JSON.stringify(body) } : {});
  return [a.status, await a.json()];
};
const id = () => { const L = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"; const w = () => Array.from({ length: 4 }, () => L[Math.random() * 32 | 0]).join(""); return `${w()}-${w()}`; };
const voter = n => String(n).repeat(16).slice(0, 16);
const press = async (card, fields) => {
  const url = new URL(card.components[0].components[0].url);
  const before = await (await fetch(url)).text();
  const a = await fetch(at + url.pathname, { method: "POST", body: new URLSearchParams({ k: url.searchParams.get("k"), ...fields }) });
  return [before, await a.text(), a.status];
};

try {
  // a letter, its card, its answer
  const a = id();
  const letter = { id: a, kind: 0, text: "الصوت <b>يقطع</b> @everyone", contact: "x", details: [["Windows", "11"], ["Last crash", "boom"]], version: "3.1" };
  assert.deepEqual(await call("/v1/letters", letter), [200, { ok: true }]);
  assert.deepEqual(await call("/v1/letters", letter), [200, { ok: true }]);
  assert.equal(cards.length, 1, "sent twice, shown once");
  assert.deepEqual(cards[0].allowed_mentions, { parse: [] });
  assert.deepEqual((await call("/v1/answers?ids=" + a))[1], { answers: {} });
  const [page, after] = await press(cards[0], { do: "answer", answer: "تم الإصلاح\nشكراً" });
  assert.ok(page.includes("&#60;b&#62;") && !page.includes("<b>يقطع"), "nothing people write becomes part of the page");
  assert.ok(after.includes("وصل ردّك"));
  assert.deepEqual((await call(`/v1/answers?ids=${a},ZZZZ-ZZZZ`))[1], { answers: { [a]: "تم الإصلاح\nشكراً" } });
  assert.equal(cards[0].embeds[0].color, 0x22c55e);
  const wrong = await fetch(`${at}/a/${a}?k=${"0".repeat(32)}`);
  assert.equal(wrong.status, 403);

  assert.ok(cards[0].embeds[0].description.includes("<b>يقطع") && cards[0].components[0].components.length === 2);
  assert.ok(cards[0].embeds[0].fields.some(f => f.value.includes("<t:")) && cards[0].embeds[0].fields.every(f => f.value.length <= 1024));

  // a theme: published at once, changed, rated, hidden
  const t = id(), hex = () => Array.from({ length: 21 }, () => (Math.random() * 0xffffff | 0).toString(16).padStart(6, "0").toUpperCase()).join("-");
  const colors = hex(), code = `SMC1;ليل <i>;me;${colors};36;0F1219-3E3D3E;180;2F2E2F-405323`;
  const picture = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  assert.equal((await call("/v1/themes", { id: t, voter: voter(1), code: code.replace("ليل", "www.x.com"), picture }))[0], 400);
  assert.equal((await call("/v1/themes", { id: t, voter: voter(1), code: code.replace("ليل", "قديم"), picture, version: "3.1" }))[0], 200);
  assert.ok(cards[1].png && cards[1].embeds[0].image.url === "attachment://theme.png");
  const mine = async () => (await call("/v1/themes"))[1].themes.find(x => x.id === t);
  assert.equal((await mine()).code.split(";")[1], "قديم <i>");
  assert.equal((await call("/v1/themes", { id: t, voter: voter(1), code }))[0], 200, "its maker changes it");
  assert.equal((await mine()).code, code);
  assert.equal((await call("/v1/themes", { id: t, voter: voter(2), code: code.replace(colors, hex()) }))[0], 409, "nobody else does");
  assert.equal((await call("/v1/themes", { id: id(), voter: voter(2), code: code.replace("ليل", "x") }))[0], 409);
  assert.equal((await call("/v1/themes", { id: id(), voter: voter(2), code: "SMC1;x;y;zz;1;" }))[0], 400);
  assert.equal((await call(`/v1/themes/${t}/vote`, { voter: voter(1), score: 10 }))[0], 403);
  assert.deepEqual(await call(`/v1/themes/${t}/vote`, { voter: voter(2), score: 9 }), [200, { sum: 9, votes: 1 }]);
  assert.deepEqual(await call(`/v1/themes/${t}/vote`, { voter: voter(2), score: 6 }), [200, { sum: 6, votes: 1 }]);
  assert.deepEqual(await call(`/v1/themes/${t}/vote`, { voter: voter(3), score: 10 }), [200, { sum: 16, votes: 2 }]);
  for (const bad of [0, 11, 5.5, "9"]) assert.equal((await call(`/v1/themes/${t}/vote`, { voter: voter(4), score: bad }))[0], 400);
  await call(`/v1/themes/${t}/vote`, { voter: voter(4), score: 1 }); await call(`/v1/themes/${t}/vote`, { voter: voter(5), score: 1 });
  assert.equal((await call(`/v1/themes/${t}/vote`, { voter: voter(6), score: 1 }))[0], 429, "no crowd behind one address");
  const [look, out] = await press(cards[1], { do: "hide" });
  assert.ok(look.includes("<svg") && !look.includes("<i>") && out.includes("مخفي"));
  assert.equal(await mine(), undefined);
  assert.equal((await call("/v1/themes", { id: t, voter: voter(1), code }))[0], 403, "hidden stays hidden");
  const u = id();
  await call("/v1/themes", { id: u, voter: voter(1), code: code.replace(colors, hex()) });
  assert.equal((await call(`/v1/themes/${u}/remove`, { voter: voter(2) }))[0], 403);
  assert.equal((await call(`/v1/themes/${u}/remove`, { voter: voter(1) }))[0], 200);
  assert.equal((await call("/v1/themes"))[1].themes.find(x => x.id === u), undefined);

  // five for each person; removing one makes room, changing one is always possible
  const many = Array.from({ length: 5 }, id), one = n => ({ id: n, voter: voter(7), code: code.replace(colors, hex()) });
  for (const n of many) assert.equal((await call("/v1/themes", one(n)))[0], 200);
  const six = await call("/v1/themes", one(id()));
  assert.ok(six[0] === 409 && six[1].error.includes("5 themes"), JSON.stringify(six));
  assert.equal((await call("/v1/themes", one(many[0])))[0], 200);
  assert.equal((await call(`/v1/themes/${many[1]}/remove`, { voter: voter(7) }))[0], 200);
  assert.equal((await call("/v1/themes", one(id())))[0], 200);

  assert.equal((await call("/v1/rating", { stars: 2, version: "3.1" }))[0], 200);
  let last; for (let i = 0; i < 12; i++) last = (await call("/v1/letters", { ...letter, id: id() }))[0];
  assert.equal(last, 429);
  console.log("all fine", process.argv[2] === "links" ? cards.slice(0, 2).map(c => c.components[0].components[0].url) : "");
} finally { discord.close(); }
