<p align="center"><img src="docs/images/banner.svg" alt="Offline Copy: mirror a website into a folder that works offline" width="100%"></p>

# offline-copy

A Rust CLI + GUI that mirrors a website into a self-contained offline copy.
Built for token/cookie-gated member areas (like a paid course vault): pass the
entry link exactly as you received it and the session established by its
redirect is carried through the entire crawl.

| Feature | What it does |
|---|---|
| **Mirror** | Crawls same-host pages and their assets, with depth, page-count, host and path filters. Respects robots.txt by default. |
| **Login capture** | Opens Chrome or Edge in an isolated incognito window, you log in, and the session cookies are copied into the app (GUI only). |
| **Video download** | Swaps Vimeo/YouTube embeds for local MP4s while mirroring, or downloads a single video from the DOWNLOAD tab. Needs yt-dlp and ffmpeg. |
| **Offline output** | Rewrites links to relative paths, saves the entry page as `index.html` and writes a run report next to it. |

## Build

```
cargo build --release
```

Binary: `target\release\offline-copy.exe`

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

```mermaid
sequenceDiagram
    actor U as You
    participant A as offline-copy
    participant B as Chrome or Edge
    participant S as Website

    U->>A: Enter the site URL, click LOGIN+CAPTURE
    A->>B: Start incognito with a temporary profile and a local debugging port
    B->>S: Open the site URL
    A->>B: Connect to DevTools on localhost
    par You log in
        U->>B: Log in as usual
        B->>S: Submit login
        S-->>B: Set session cookies
    and The app polls until DONE, browser closed, or 10 minutes
        loop About every 1.5 seconds
            A->>B: Network.getCookies for the site URL
            B-->>A: Cookies, including HttpOnly
        end
    end
    U->>A: Press DONE
    A->>B: Read the cookies one last time
    B-->>A: Latest cookies
    A->>B: Close the browser, delete the temporary profile
    alt Cookies were captured
        A-->>U: COOKIES field filled in
    else None found
        A-->>U: Error, no cookies were captured
    end
```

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
| `-m, --max-depth <N>` | max link depth for pages (default 4) |
| `--max-pages <N>` | safety cap on pages (default 500) |
| `--concurrency <N>` | parallel requests (default 4) |
| `--delay <MS>` | politeness delay after each batch of parallel requests |
| `--ignore-robots` | bypass robots.txt (default: respected) |
| `--with-videos` | download Vimeo/YouTube embeds, swap iframes for local players |
| `--max-videos <N>` | cap video downloads |
| `--ffmpeg <PATH>` | ffmpeg for merging (auto-detected from PATH otherwise) |
| `-u, --user-agent <UA>` | User-Agent header (default `Mozilla/5.0 (compatible; offline-copy/0.1)`) |
| `-q, --quiet` | errors + summary only |

## How it works

```mermaid
flowchart TD
    start(["Entry URL"]) --> robots{"Entry path allowed by robots.txt?"}
    robots -- "no" --> refused(["Stop with an error"])
    robots -- "yes, or --ignore-robots" --> fetch

    subgraph crawl ["1. Crawl, in parallel batches until the queue is empty"]
        fetch["Fetch the next URLs with cookies, following redirects"]
        fetch -- "ok" --> save["Save under the final URL's path"]
        fetch -- "robots.txt block, network error, HTTP 4xx/5xx" --> fail["Record a failure"]
        save -- "HTML or CSS" --> refs["Collect links and asset references"]
        save -- "other asset" --> kept["Keep as is"]
        refs --> filter{"Allowed host and path, within limits, new?"}
        filter -- "yes, add to queue" --> fetch
        filter -- "no" --> skip["Not fetched"]
    end

    crawl -- "no page saved" --> nothing(["Stop with an error"])
    crawl -- "queue empty" --> pin["Pin the entry page as index.html"]
    pin --> rewrite["2. Rewrite links in HTML and CSS to relative paths"]
    rewrite -- "--with-videos" --> video["3. Download embeds with yt-dlp, swap iframes for local players"]
    rewrite -- "no videos" --> report(["Write the report file and show the summary"])
    video --> report
```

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

Pressing ABORT in the GUI stops the crawl after the current batch. The files
saved so far are kept, but their links are not rewritten and no report file is
written.

## Notes and limits

- Only same-host links are followed (add `--include-host` for CDNs).
- Links that 404 on the live site stay broken in the copy and are listed in
  the summary and `_offline-copy-report.txt`.
- Off-site links (Google Sheets, TradingView, payment pages...) remain
  absolute — they need internet when clicked.
- Content behind expiring sessions: re-run while your session is valid.
- Respect copyright: mirror only content you have legitimate access to, and
  keep copies for personal use.
