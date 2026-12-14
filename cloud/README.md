# The server of SMC

Themes people share and rate, and letters to the developer with their answers. One Cloudflare Worker and one D1 database;
the free plan is enough. Without it SMC still works: letters go to Discord or GitHub, themes come from `themes.txt`.

    npx wrangler login
    npx wrangler d1 create smc                              # put its id into wrangler.toml
    npx wrangler d1 execute smc --remote --file schema.sql
    npx wrangler secret put DISCORD                         # the webhook where letters arrive
    npx wrangler secret put ADMIN                           # a long random word; it signs the developer's links
    npx wrangler deploy                                     # its address goes into C:/smc_build/cloud.txt

Try it here: the two secrets in `.dev.vars` (never in git), then `npx wrangler d1 execute smc --local --file schema.sql`
and `npx wrangler dev`. `test.mjs` goes through everything with a made-up Discord.

| | |
|---|---|
| `GET /v1/themes` | the themes everybody can see, with the sum and number of their ratings |
| `POST /v1/themes` | publish one, at once; the developer gets a card and can hide it. The same id from its maker changes it; five for each person at once |
| `POST /v1/themes/<id>/remove` | its maker takes it back |
| `POST /v1/themes/<id>/vote` | 1 to 10, one for each person, can be changed, not for one's own |
| `POST /v1/letters` | a report, an idea, a message |
| `POST /v1/rating` | the small question in the sidebar |
| `GET /v1/answers?ids=` | answers to letters whose numbers one knows |
| `/a/<id>?k=`, `/all?k=` | the developer's pages; `k` is signed, and opening one changes nothing |
