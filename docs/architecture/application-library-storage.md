# Application library storage

13 October 2026. Application startup uses `$XDG_DATA_HOME/lasercraft/library.sqlite3`,
falling back to `$HOME/.local/share/lasercraft/library.sqlite3`. Relative XDG paths
are ignored. Plain headless/test session constructors do not discover owner data.

SQLite (`rusqlite` 0.32.1, bundled SQLite) provides transactional replacement of
catalogue records and independently updated application preferences. Schema 1
uses `PRAGMA user_version`, a settings key/value table, a catalogue provenance
and digest row, and material rows preserving complete source JSON and hashes.
Unknown schema versions fail without migration or replacement. Failed imports
retain the last accepted database and live catalogue. Reads use a transaction
so a concurrent import cannot mix old provenance with new records.

Reliability campaign, 26 October: schema admission accepts only the SQLite
catalog produced by the canonical initializer, including its automatic primary-key
index. Schema0 must have no schema objects before initialization; initialization
uses an IMMEDIATE transaction and rechecks the version after acquiring ownership.
Schema1 requires the canonical tables, columns and constraints, with no additional
tables, indexes, views, triggers or SQLite statistics/sequence objects. Externally
rewritten SQL, including whitespace-equivalent definitions, is unsupported. Invalid
stores are refused without repair or migration. This is a connection-admission
check, not a lease against external schema rewrites after admission.

Material provider calls now use per-Session admission and cancellation. Shutdown
closes admission, signals cancellation and drains the admitted synchronous caller
outside Session locks. The final publication checks cancellation, closure and
catalogue identity. Explicitly injected providers never fall back to ambient HTTP.
Providers that ignore cancellation, in-flight HTTP and admitted storage writes can
delay draining; no bounded shutdown claim applies to those tails.

Normal startup restores the bounded recent-material cache, not the legacy full
catalogue or JSON export. Existing SVG/display preferences migrate from the
established config JSON path only when the database has no preference row.
Project content, retained material bindings and per-artwork settings remain in
project files and undo history, independently of the browsing cache.

As of 20 October 2026, `settings.remembered_simulator` stores the last successfully
verified normal-picker simulator endpoint. Normal desktop startup attempts one
fresh connection using the fixed simulator certificate pin and expected model,
power and firmware. Failed attempts remain available for ordinary reconnect;
explicit disconnect does not trigger a retry during that session. A later verified
selection replaces the saved endpoint. Private hardware credentials, attended
permits, document state and processing operations are never restored by this
record. Synthetic test startup skips restoration. Storage errors do not turn a
failed connection into a remembered one.

Discovery groups replies by model code, device ID and serial, rather than display
name or IP address. Multiple routes produce one row, preferring loopback and then
numeric IPv4 order. The selected reply keeps its own trust classification; UDP
identity alone still grants no connection or processing authority.

The acquired owner snapshot contains 1,848 materials and 5,418 recipe variants,
acquired on 10 October against Studio 1.9.11 / M1 Ultra extension 1.9.36.
See acquisition evidence. Browsing and
application continue through the shared controller with exact recipe identities
and existing compatibility guards. A 20 W search response can include 10 W
variants; storage does not weaken matching. Importing via the Material dialog
persists the validated snapshot before changing the running application library.
For application sessions SQLite is the sole write authority: acquisition import
leaves the legacy JSON cache unchanged. Standalone sessions retain their explicit
JSON cache write behavior. Tab activation transfers current catalogue and font
registry authority without transferring document history.

## Online browsing and Recent — owner direction, 20 October 2026

Normal desktop sessions browse xTool's public service on demand. Search fetches
one page of metadata plus the category tree; opening a material fetches only its
detail if not already cached. No full-library download runs at startup. Search
uses the supported ZH009 / 20 W / LASER_PLANE query, with text/category/subcategory
filters sent to the service. Network work happens outside the session lock,
with bounded response sizes, timeouts, one concurrent material network operation,
GUI search debounce, stale-generation rejection and bounded latest-query retry.

`settings.recent_materials` stores up to 50 viewed material records, their
response hashes, a validated partial catalogue with checksum, and a separate MRU
order. Reads are bounded to 20 MB. Updating this blob is atomic; validation or
write failure leaves the live catalogue unchanged. Recent filtering happens
before MRU pagination; viewing an existing entry moves it to the front. Restart
restores this small cache. Recent requires no network, and failed online search
falls back to clearly labelled recent results. An uncached material whose detail
cannot be fetched is refused without substituting another recipe.

Legacy full-catalogue tables and explicit imports are preserved; they are not
silently deleted or used by normal startup. Explicit import/export tooling remains
available separately. Existing saved designs retain their frozen settings and
provenance even after cache eviction or online changes. Local custom-material
authoring is a separate future feature; unavailable controls remain labelled.
This supersedes the earlier same-day automatic full-download implementation.

On 20 October 2026, the public query reported 1,849 materials (the 10 October
snapshot had 1,848). This is the supported query's coverage, not all device/head
combinations or a physical qualification of the recipes. Catalogue application
now resolves exact compatible source defaults, then first compatible source row;
no per-operation approvals are required. Missing operation presets retain current
settings with non-official provenance. Unsupported active fields remain explicit
refusals. Live network acquisition evidence is recorded with the current feature.

## Material photographs

Material summaries expose `thumbnail_url` from the first supported public `images`
entry (detail first, then list). Process-effect images and shopping links are not
material photographs. Only HTTPS `image-res.xtool.com/resource/` and
`storage-us.atomm.com/resource/` URLs are supported; test hosts are excluded.
Observed 13 October: the former redirects to the latter, retaining the image path.
The loader validates each of at most three redirect targets, shares a 15-second
request budget, caps downloads at 8 MiB, bounds decoding to 8192 pixels per side
and 64 MiB, and stores an atomic 256-pixel PNG under
`material-thumbnails/<SHA256-original-URL>.png` beside the database.
The UI runs at most four background fetches for the current page; offline mode only
reads validated cached images. Ordinary unit tests perform no network requests.
An ignored explicit acquisition test exercises public downloads and offline reads.
**Retry images** clears transient download failures; valid photographs remain cached.

Read-only public source acquisition succeeded for material 1 (Basswood) and 1137
(Birch), both 1024 × 1024 PNGs. Original downloaded SHA-256 values are respectively
`4370bc2258c95da50c30f25b795f0ebdd5d6082ae6a858a4e7a1318779fc8940`
and `9b7c0da8ccf337c3bdbd978829e7d72c30b905bdf27a519ba59e0468508ae9ea`.
Local raw/derived image evidence remains ignored; it is not bundled vendor art.

## Remembered editing defaults — 20 October 2026

`settings.editor_defaults` stores a validated, versioned snapshot bounded to 64 KiB:
the last applied material, last selected vector operation, and separate Score,
Engrave and Cut profiles. Viewing Recent entries alone does not choose a material.
Successful guarded edits persist these choices before committing document changes;
failed validation or storage writes leave both document and defaults unchanged.

New designs and normal startup inherit the material, and newly created vector
artwork inherits the remembered operation and profiles. Existing project content
and copied bindings keep their own settings. No geometry or device/setup authority
is restored. Selecting Unknown or a material without an operation preset retains
that operation's last values with non-official provenance. Recipe attribution is
kept only when it matches the destination document's material. Defaults work
independently of Recent eviction and do not make a fresh document dirty.

See [verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/remembered-material-defaults-20261020/README.md).
