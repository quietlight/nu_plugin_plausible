# nu_plugin_plausible

fiordlandpacks.nz's [Plausible](https://plausible.io) stats as nushell
commands, read-only:

```nu
plausible chart | save -f visitors.png    # 7-day average of visitors, against last year
plausible report | to yaml                # the week against the week before and last year
plausible visits --around 'Wed, 4 Mar 2026 10:31:07 +1300' | to yaml
plausible stats visitors bounce_rate --by [source] --range 30d
```

`help plausible` and `help plausible visits` (and so on) explain every option and
column. In short:

- **`chart`** returns PNG bytes: the 7-day moving average for the last
  `--days` (default 30) complete days, and the same weekdays 52 weeks earlier.
- **`report`** is a record of tables: `totals`, `goals` (pack clicks, Order
  Now, Contact Submit ...), top 10 `sources`, `countries` and `pages`, and
  `lead_visits`, the visits that ended in a contact or an order.
- **`visits`** lists what individual visitors probably did (below).
- **`stats`** is any other breakdown: metrics, `--by`, `--where`, `--range`.

All times are NZ time, whatever the machine's clock is set to.

## What `visits` can and cannot tell you

Plausible has no visitor ids. `visits` joins rows that share an hour, place,
device, browser, source and entry page. On a quiet site that is nearly
always one person, but it is an inference:

- two alike visitors in the same hour become one row; `visitors` above 1 shows it;
- ad blockers hide some people entirely, so no match means nothing;
- places come from IP addresses, and VPNs and mobile networks move them;
- a `Contact Submit` near an email's time is a likely match, never proof.

Used with `--around`, this can connect a named person's email to their
browsing. Treat the result as private: a hint for triage, not something to
quote to the customer.

## A narrow capability

The plugin exists so an agent's nu environment can read these stats without
being handed `http post`. It can only:

- reach `https://plausible.io/api/v2/query` (compiled in, no URL argument);
- ask about `fiordlandpacks.nz` (compiled in; change `SITE` and `TIMEZONE` in
  `src/api.rs` to use it for another site);
- read: the Stats API cannot change anything.

Plausible allows 600 requests an hour. `report` uses 18, `visits` 3 to 5,
`chart` 2 and `stats` 1.

The key (a Stats API key) is read from `~/.config/plausible/api_key`, falling
back to `$env.PLAUSIBLE_API_KEY`. Prefer the file: an agent's script can read
`$env`, and the file can be kept off the agent's readable paths.

## Install

Needs Rust and nushell 0.117.x. The plugin protocol is locked to nu's minor
version, so the plugin's `nu-plugin`/`nu-protocol` versions must match your nu.

```nu
cargo install --git https://github.com/quietlight/nu_plugin_plausible --locked
plugin add ~/.cargo/bin/nu_plugin_plausible
plugin use plausible
```

From a checkout, `cargo install --path . --locked` does the same. For op, list `plausible` in a profile's `plugins`: op finds
`nu_plugin_plausible` on `PATH` and registers it itself.

## License

MIT, see [LICENSE](LICENSE). The embedded Liberation Sans fonts are under the
SIL Open Font License, see [fonts/LICENSE-liberation.txt](fonts/LICENSE-liberation.txt).
