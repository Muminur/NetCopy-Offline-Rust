<p align="center"><img src="docs/images/banner.svg" alt="Offline Copy: Mirror websites. Download videos. Keep them offline." width="100%"></p>

# offline-copy

Mirror a website into a self-contained offline copy, and download videos from
major video sites such as YouTube, Vimeo, TikTok and X/Twitter. One Rust app:
the GUI does both, and the CLI mirrors sites, including their embedded
Vimeo/YouTube videos.

Mirroring is built for token/cookie-gated member areas (like a paid course
vault): pass the entry link exactly as you received it and the session
established by its redirect is carried through the entire crawl. Video
downloads are handled by [yt-dlp](https://github.com/yt-dlp/yt-dlp), which
lists over a thousand supported sites.

| Feature | What it does |
|---|---|
| **Website mirror** | Crawls same-host pages and their assets, with depth, page-count, host and path filters. Respects robots.txt by default. |
| **Video downloader** | Paste a link from YouTube, Vimeo or another site yt-dlp supports and save it as video (up to 1080p, or best available) or as MP3 audio (GUI only). Needs yt-dlp and ffmpeg. |
| **Embedded videos in mirrors** | Downloads the Vimeo/YouTube embeds on mirrored pages as MP4 files and swaps each one for a local player (`--with-videos`). Needs yt-dlp and ffmpeg. |
| **Login capture** | Opens Chrome or Edge in an isolated incognito window, you log in, and the session cookies are copied into the app for mirroring (GUI only). |
| **Offline output** | Rewrites links between saved files to relative paths, saves the entry page as `index.html` and writes a run report next to it. |

## Screenshots

<p align="center">
  <img src="docs/images/mirror-running.png" width="100%" alt="MIRROR tab during a run: page and asset counters, a progress bar, the ABORT button and a live log of saved files"><br>
  <em>Mirroring a site, with live progress</em>
</p>

<table>
  <tr>
    <td width="50%" align="center"><img src="docs/images/mirror-report.png" width="100%" alt="MIRROR tab after a run with RUN REPORT open: 11 pages, 10 assets and one page blocked by robots.txt"><br><em>Run report after a finished mirror</em></td>
    <td width="50%" align="center"><img src="docs/images/offline-result.png" width="100%" alt="Home page of the mirrored demo site opened from disk, with its styles and images loaded"><br><em>The copy opened offline, from disk</em></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/images/download-tab.png" width="100%" alt="DOWNLOAD tab with a YouTube link entered, quality choices, and yt-dlp and ffmpeg shown as READY"><br><em>Video downloader</em></td>
    <td width="50%" align="center"><img src="docs/images/download-running.png" width="100%" alt="DOWNLOAD tab during a download: 59.7% shown on the progress bar, the CANCEL button and yt-dlp's live log with speed and time left"><br><em>Downloading a video, with live progress</em></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/images/mirror-advanced.png" width="100%" alt="MIRROR tab with ADVANCED open: page depth, page limit, parallel requests, delay, headers, and host and path filters"><br><em>Advanced options</em></td>
    <td width="50%" align="center"><img src="docs/images/help-tab.png" width="100%" alt="HELP tab with tool status, supported video platforms and short how-to steps"><br><em>Built-in help and tool status</em></td>
  </tr>
</table>

Screenshots show the app mirroring a small demo site served on localhost, and
downloading Big Buck Bunny, an open-licensed film by the Blender Foundation.

## Download videos

The **DOWNLOAD** tab saves a video, or just its audio, from a link you paste.

**Supported sites.** Downloads are handled by yt-dlp, so the sites it supports
are the sites you can use: YouTube, Vimeo, Dailymotion, Twitch, TikTok,
Facebook, Instagram, X/Twitter, SoundCloud, Bilibili and many more. See
[yt-dlp's full list](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md).
Sites change often, so whether a given one works depends on your installed
yt-dlp version; if a download fails, update yt-dlp first.

**How to use it**

1. Run `offline-copy.exe` with no arguments and open the **DOWNLOAD** tab.
2. Paste the link into **VIDEO URL**.
3. Choose a folder in **SAVE TO**, or leave it empty to use `downloads` in the
   folder the app was started from.
4. Pick a **QUALITY** (see below).
5. Press **DOWNLOAD**. A progress bar with the percentage and the log show how
   far it is; **CANCEL** stops it right away. When it finishes, the path of the
   saved file is shown.

| QUALITY | What you get |
|---|---|
| **best 1080p** (default) | The best video and audio up to 1080p, merged into one file |
| **best available** | The best video and audio the site offers, with no resolution limit |
| **MP3 (audio only)** | The audio track, converted to MP3 |

Files are named after the video's title. The video container (MP4, WebM, MKV)
depends on the formats the site provides. Existing files are not overwritten: a
video that is already in the folder is not downloaded again and the existing
file is shown, and an MP3 whose name is taken is saved as `Title (2).mp3`.

**One video per link.** A link to a video that is part of a playlist downloads
that video only. Links to a whole playlist or channel, and posts that hold
several videos, are refused with a message.

**Requirements.** yt-dlp and ffmpeg are separate programs and are not bundled.
On Windows, install them with:

```
winget install yt-dlp.yt-dlp
winget install Gyan.FFmpeg
```

Restart the app afterwards; the DOWNLOAD and HELP tabs show whether each one is
`READY` or `MISSING`. yt-dlp is found on your PATH or as a Python module
(`pip install yt-dlp`). ffmpeg is found on your PATH or in a few common install
folders. Without ffmpeg, MP3 is unavailable and video falls back to formats
that already include sound, which can mean lower quality.

**Limits.** DRM-protected streams cannot be downloaded. Cookies from
LOGIN+CAPTURE are used for mirroring only and are not passed to yt-dlp, so
videos that require a login may not download.

**From the command line.** The standalone downloader is GUI only. To save the
Vimeo/YouTube videos embedded in a site, mirror it with `--with-videos`:

```
offline-copy "https://example.com" --with-videos
```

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
- **DOWNLOAD** — the video downloader: paste a link, pick a quality and a
  folder, press DOWNLOAD (see [Download videos](#download-videos)).
- **HELP** — system status (yt-dlp / ffmpeg detection with install steps),
  popular supported platforms with a link to yt-dlp's full list, and
  step-by-step guides.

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
| `-c, --cookie "k=v; k2=v2"` | extra cookies, sent to the site itself and to `--include-host` hosts only |
| `-H, --header "Name: value"` | extra header, repeatable (e.g. Authorization), sent to the same hosts only |
| `--include-host <HOST>` | treat this host as part of the site: mirror it too and send it your cookies and headers, repeatable |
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
| `-q, --quiet` | no progress output; prints one line if some items failed |

## How it works

```mermaid
flowchart TD
    start(["Entry URL"]) --> robots{"Entry path allowed by robots.txt?"}
    robots -- "no" --> refused(["Stop with an error"])
    robots -- "yes, or --ignore-robots" --> fetch

    subgraph crawl ["1. Crawl, in parallel batches until the queue is empty"]
        fetch["Fetch the next URLs, following redirects; each host gets only its own cookies"]
        fetch -- "ok" --> save["Save under the final URL's path"]
        fetch -- "robots.txt block, network error, timeout, HTTP 4xx/5xx" --> fail["Record a failure"]
        save -- "HTML or CSS" --> refs["Collect links and asset references"]
        save -- "other asset" --> kept["Keep as is"]
        refs --> filter{"Allowed host and path, within limits, new?"}
        filter -- "yes, add to queue" --> fetch
        filter -- "no" --> skip["Not fetched"]
    end

    crawl -- "no page saved" --> nothing(["Stop with an error"])
    crawl -- "queue empty" --> pin["Pin the entry page as index.html"]
    pin --> rewrite["2. Rewrite links in HTML and CSS: saved files to relative paths, the rest to the live site"]
    rewrite -- "--with-videos" --> video["3. Download embeds with yt-dlp, swap iframes for local players"]
    rewrite -- "no videos" --> report(["Write the report file and show the summary"])
    video --> report
```

1. **Crawl** — fetches the entry URL, follows redirects manually (capturing
   every `Set-Cookie`, so token-entry links work), keeps a map of
   `requested URL -> final URL`, and mirrors every same-host page and asset at
   a path matching its final URL. Extensionless pages become `<dir>/index.html`
   so relative links keep working. robots.txt is honored unless disabled.
   Cookies set by a server go back to that server (or its cookie domain) only;
   your own cookies and headers never follow a redirect to a foreign host. A
   server that cannot be reached within 15 seconds, or sends nothing for 60,
   counts as a failure.
2. **Rewrite** — reopens every saved HTML and CSS file and rewrites
   `href`/`src`/`srcset`/CSS `url()` targets that were saved to relative paths.
   Links to pages that redirected are resolved through the redirect map.
   Relative links to anything that was not saved are turned into live-site URLs.
   Absolute links to other sites are left untouched.
3. **Videos** — with `--with-videos`, finds Vimeo/YouTube iframes, downloads
   each via yt-dlp (best quality up to 1080p, merged to MP4 with ffmpeg) and
   replaces the iframe with a local `<video controls>` element. Requires
   yt-dlp (or `python -m yt_dlp`) and ffmpeg.

The entry page is always pinned to the output root as `index.html`, so the
output folder has one obvious entry point. If you start from a deeper page, that
page takes the place of the site's own home page in the copy.

Pressing ABORT in the GUI stops the crawl right away, without waiting for
pending requests. The files saved so far are kept, but their links are not
rewritten and no report file is written. During the video step, ABORT stops the
current download; links are already rewritten by then and the report is written.

## Notes and limits

- Only same-host links are followed (add `--include-host` for CDNs).
  `example.com` and `www.example.com` count as the same host; any other
  subdomain needs `--include-host`.
- Links to pages that were not saved (404, robots.txt, depth or page limits)
  point at the live site. Failed items are listed in the summary and in
  `_offline-copy-report.txt`.
- Off-site links (Google Sheets, TradingView, payment pages...) remain
  absolute — they need internet when clicked.
- Content behind expiring sessions: re-run while your session is valid.
- Respect copyright and each site's terms: mirror or download only content you
  have the right to save, and keep copies for personal use.
