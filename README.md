# offline-copy

A Rust CLI + GUI that mirrors a website into a self-contained offline copy.
Built for token/cookie-gated member areas (like a paid course vault): pass the
entry link exactly as you received it and the session established by its
redirect is carried through the entire crawl.

## GUI

Run the exe with no arguments (or double-click it):

```
offline-copy.exe
```

The window has three tabs:

- **MIRROR** — the full site mirroring flow: entry URL, output folder, cookies,
  video-embed grab, advanced options, live progress and a RUN REPORT.
- **DOWNLOAD** — dedicated video downloader for YouTube, Vimeo, Twitter/X,
  TikTok and 1000+ more platforms (powered by yt-dlp): pick a quality
  (1080p / best / MP3 audio-only), a folder and press DOWNLOAD.
- **HELP** — live system status (yt-dlp / ffmpeg detection with install
  steps), the full supported-platforms list, and step-by-step guides.

A shared neon log tracks every operation; Cancel/Abort is always available.
The finished mirror opens from the output folder's `index.html`.

## Logging in (cookie capture)

Instead of pasting cookies by hand, click **LOGIN+CAPTURE**: the app opens an
isolated incognito browser window (Chrome or Edge — no extensions, no sync, no
sign-in) on the site, you log in normally, then press **DONE**. The session
cookies — including HttpOnly ones — are pulled straight from the browser into
the COOKIES field, ready for the crawl.

## Build

```
cargo build --release
```

Binary: `target\release\offline-copy.exe`

## CLI usage

```text
# token-gated vault (token URL sets the session cookie via redirect)
offline-copy "https://example.com/api/vault/enter?t=..." -o my-vault --with-videos

# plain public site
offline-copy "https://example.com" -o example-offline

# site behind a login cookie you already have
offline-copy "https://example.com/members" --cookie "session=abc123"

# site with CDN assets on another host
offline-copy "https://example.com" --include-host assets.example.com
```

Then open `output\index.html` in a browser — no internet needed.

## Options

| flag | meaning |
|---|---|
| `-o, --output <DIR>` | output directory (default `./offline-<host>`) |
| `-c, --cookie "k=v; k2=v2"` | extra cookies sent on every request |
| `-H, --header "Name: value"` | extra header, repeatable (e.g. Authorization) |
| `--include-host <HOST>` | mirror assets from this host too, repeatable |
| `--include-path <SUB>` | only crawl paths containing SUB, repeatable |
| `--exclude-path <SUB>` | skip paths containing SUB, repeatable |
| `-d, --max-depth <N>` | max link depth for pages (default 4) |
| `--max-pages <N>` | safety cap on pages (default 500) |
| `-p, --concurrency <N>` | parallel requests (default 4) |
| `--delay <MS>` | politeness delay per request |
| `--ignore-robots` | bypass robots.txt (default: respected) |
| `--with-videos` | download Vimeo/YouTube embeds, swap iframes for local players |
| `--max-videos <N>` | cap video downloads |
| `--ffmpeg <PATH>` | ffmpeg for merging (auto-detected from PATH otherwise) |
| `-q, --quiet` | errors + summary only |

## How it works

1. **Crawl** — fetches the entry URL, follows redirects manually (capturing
   every `Set-Cookie`, so token-entry links work), keeps a map of
   `requested URL -> final URL`, and mirrors every same-host page and asset at
   a path matching its final URL. Extensionless pages become `<dir>/index.html`
   so relative links keep working. robots.txt is honored unless disabled.
2. **Rewrite** — reopens every saved file and rewrites `href`/`src`/`srcset`/
   CSS `url()` targets to relative paths. Links to pages that redirected are
   resolved through the redirect map. External links are left untouched.
3. **Videos** — with `--with-videos`, finds Vimeo/YouTube iframes, downloads
   each via yt-dlp (best quality up to 1080p, merged to MP4 with ffmpeg) and
   replaces the iframe with a local `<video controls>` element. Requires
   yt-dlp (or `python -m yt_dlp`) and ffmpeg.

The entry page is always pinned to the output root as `index.html`, so the
output folder has one obvious entry point.

## Notes and limits

- Only same-host links are followed (add `--include-host` for CDNs).
- Links that 404 on the live site stay broken in the copy and are listed in
  the summary and `_offline-copy-report.txt`.
- Off-site links (Google Sheets, TradingView, payment pages...) remain
  absolute — they need internet when clicked.
- Content behind expiring sessions: re-run while your session is valid.
- Respect copyright: mirror only content you have legitimate access to, and
  keep copies for personal use.
