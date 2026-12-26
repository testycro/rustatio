> [!IMPORTANT]
> Added since the original project:
> - Admin daemon built into the app (written in Rust, no extra process), with menu integration (demo available on WASM), with default rules and a new preset.
> - Configurable BitTorrent client definitions.
> - Interface available in English, French, Spanish, German and Russian (automatic or chosen in Settings > General).
> - Statistics page: global figures, consistency check, bandwidth caps and detection tips check, with one-click fixes.
> - Tracker errors no longer stop the torrent: it switches to a degraded mode and retries automatically.
> - Overall progress shown in the grid view instead of download progress.
> - Old dark and old light theme families.
> - Built for 1000+ torrents: bulk actions show at once, a tracker that is down no longer delays the others, and the state survives restarts and crashes.
> - Multiple security fixes and bug fixes (presets, seed time, torrent names in logs, trackers down...).
> - Micromanagement, updates and restarts are no longer a problem :)
>
> **To do:** test on macOS.

<div align="center">
  <img src="rustatio-desktop/icons/icon.png" alt="Rustatio++ Logo" width="128" height="128">
</div>

# 🚀 Rustatio++

A modern, cross-platform BitTorrent ratio management tool that emulates popular torrent clients. Built with Rust and Tauri for a fast, native desktop experience.

Accurately simulate seeding behavior by emulating **uTorrent**, **qBittorrent**, **Transmission**, **Deluge**, **BitTorrent**, or **rTorrent** with customizable upload/download rates and tracker interactions.

> [!IMPORTANT]
> This tool is for **educational purposes only**. Manipulating upload/download statistics on BitTorrent trackers may violate the terms of service of private trackers and could result in account suspension or ban. Use at your own risk.

## 📸 Screenshots

The images follow the light or dark theme of your browser.

### Instances and watch folder

<table>
  <tr>
    <td width="50%">
      <a href="screenshots/fork/instances-light.webp">
        <picture>
        <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/instances-dark.webp">
        <img src="screenshots/fork/instances-light.webp" alt="Instances grid with filters">
        </picture>
      </a>
      <p align="center"><em>Instances grid with filters</em></p>
    </td>
    <td width="50%">
      <a href="screenshots/fork/watch-light.webp">
        <picture>
        <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/watch-dark.webp">
        <img src="screenshots/fork/watch-light.webp" alt="Watch folder explorer">
        </picture>
      </a>
      <p align="center"><em>Watch folder explorer</em></p>
    </td>
  </tr>
</table>

### Admin daemon

<p align="center">
<a href="screenshots/fork/daemon-rules-light.webp">
  <picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/daemon-rules-dark.webp">
  <img src="screenshots/fork/daemon-rules-light.webp" alt="Daemon rules editor, workflow view" width="100%">
  </picture>
</a>
<br><em>Daemon rules editor, workflow view</em>
</p>

### Statistics

<p align="center">
<a href="screenshots/fork/statistics-light.webp">
  <picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/statistics-dark.webp">
  <img src="screenshots/fork/statistics-light.webp" alt="Statistics: detection tips, consistency and bandwidth checks" width="100%">
  </picture>
</a>
<br><em>Statistics: detection tips, consistency and bandwidth checks</em>
</p>

### Settings and access

<table>
  <tr>
    <td width="50%">
      <a href="screenshots/fork/clients-light.webp">
        <picture>
        <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/clients-dark.webp">
        <img src="screenshots/fork/clients-light.webp" alt="Client management">
        </picture>
      </a>
      <p align="center"><em>Client management</em></p>
    </td>
    <td width="50%">
      <a href="screenshots/fork/client-editor-light.webp">
        <picture>
        <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/client-editor-dark.webp">
        <img src="screenshots/fork/client-editor-light.webp" alt="Client editor">
        </picture>
      </a>
      <p align="center"><em>Client editor</em></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <a href="screenshots/fork/detection-tips-light.webp">
        <picture>
        <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/detection-tips-dark.webp">
        <img src="screenshots/fork/detection-tips-light.webp" alt="Detection tips">
        </picture>
      </a>
      <p align="center"><em>Detection tips</em></p>
    </td>
    <td width="50%">
      <a href="screenshots/fork/authentication-light.webp">
        <picture>
        <source media="(prefers-color-scheme: dark)" srcset="screenshots/fork/authentication-dark.webp">
        <img src="screenshots/fork/authentication-light.webp" alt="Authentication for the self-hosted version">
        </picture>
      </a>
      <p align="center"><em>Authentication for the self-hosted version</em></p>
    </td>
  </tr>
</table>

## Features

- **Modern GUI**: Built with Tauri and Svelte 5
- **Multilingual**: English, French, Spanish, German and Russian, picked from the browser or system language and changeable in Settings > General (see [Languages](#languages))
- **Cross-platform**: Linux, Windows, and macOS
- **Client emulation**: uTorrent, qBittorrent, Transmission, Deluge, BitTorrent, and rTorrent, plus your own client definitions (add, edit, duplicate, import/export)
- **Multi-instance support**: Run and manage more than a thousand torrents at the same time
- **Realistic statistics**: Randomize rates and ratio, or ramp them up progressively
- **Presets**: Built-in and custom presets, editable, duplicable and importable/exportable (the client is checked on import)
- **Stop conditions**: Stop automatically at a target ratio, upload/download amount, or seed time
- **Idle handling**: Pause announces when there are no leechers or seeders
- **Performance analytics**: Live upload/download stats and interactive charts
- **Statistics and detection check**: Global figures, per-tracker consistency and bandwidth, and a check of every torrent against the detection tips, with fixes (see [Statistics page](#statistics-page))
- **Watch folder**: Automatically load new `.torrent` files from a directory
- **Torrent archive**: Optionally keep the `.torrent` file in an archive folder when deleting a torrent
- **Admin daemon**: Rule-based automation built into the app (no extra process or configuration), with the rules editable as a list, as a workflow of blocks or as text
- **Resilient announces**: A tracker error switches the torrent to a degraded mode and retries instead of stopping it
- **VPN port sync** (Docker): Follow Gluetun's forwarded port automatically
- **TOML configuration** and detailed console logging

## Getting Started

Rustatio++ runs as a native desktop app or as a self-hosted Docker server with a web UI.

### Desktop

Download the latest release for your platform from [Releases](https://github.com/testycro/rustatio-plus-plus/releases).

**Windows**

1. Run the setup installer
2. Launch Rustatio++ from the Start Menu

**macOS**

1. Open the `.dmg` file and drag Rustatio++ to your Applications folder
2. Launch it from Applications (you may need to allow it in System Settings → Privacy & Security)

**Linux**

Debian/Ubuntu:

```bash
sudo apt install ./Rustatio_*.deb
```

Fedora/RHEL/CentOS:

```bash
sudo dnf install Rustatio-*.rpm
```

Arch Linux ([AUR](https://aur.archlinux.org/packages/rustatio-bin)):

```bash
yay -S rustatio-bin
# or
paru -S rustatio-bin
```

AppImage (universal):

```bash
chmod +x Rustatio_*.AppImage && ./Rustatio_*.AppImage
```

### Docker (Self-Hosted)

Run Rustatio++ on a server, NAS, or any Docker-enabled system and access the web UI from any device on your network.

The recommended setup routes all tracker requests through a VPN using [gluetun](https://github.com/qdm12/gluetun). The VPN is optional, but running Rustatio++ without one is at your own risk.

Create a `docker-compose.yml`:

```yaml
services:
  gluetun:
    image: qmcgaw/gluetun
    cap_add:
      - NET_ADMIN
    devices:
      - /dev/net/tun:/dev/net/tun
    environment:
      # Configure your VPN provider - see https://github.com/qdm12/gluetun-wiki
      - VPN_SERVICE_PROVIDER=protonvpn # or: mullvad, nordvpn, expressvpn, etc.
      - VPN_TYPE=wireguard # or: openvpn
      - VPN_PORT_FORWARDING=on # if you want to enable port forwarding
      # Provider-specific settings (example for ProtonVPN WireGuard)
      - WIREGUARD_PRIVATE_KEY=${WIREGUARD_PRIVATE_KEY}
      - SERVER_COUNTRIES=${SERVER_COUNTRIES:-Switzerland}
      # Gluetun control server auth (v3.39.1+ defaults to private routes)
      # Generate a key with: docker run --rm qmcgaw/gluetun genkey
      - HTTP_CONTROL_SERVER_AUTH_DEFAULT_ROLE={"auth":"apikey","apikey":"${GLUETUN_API_KEY:-CHANGE_ME}"}
    ports:
      - "${WEBUI_PORT:-8080}:8080" # Rustatio++ Web UI
    restart: unless-stopped

  rustatio:
    image: ghcr.io/testycro/rustatio-plus-plus:latest
    container_name: rustatio
    environment:
      - PORT=8080
      - RUST_LOG=${RUST_LOG:-trace}
      - VPN_PORT_SYNC=${VPN_PORT_SYNC:-on} # follow gluetun's forwarded port
      - GLUETUN_CONTROL_SERVER_API_KEY=${GLUETUN_API_KEY:-CHANGE_ME}
      - PUID=${PUID:-1000}
      - PGID=${PGID:-1000}
      - TZ=Europe/Paris
      - DAEMON_ENABLED=true  # Admin Daemon
      - WATCH_AUTO_START=true  # Set to true to auto-start faking new torrents
      # Optional: protect the web UI with a secret token
      # - AUTH_TOKEN=${AUTH_TOKEN:-CHANGE_ME}
    volumes:
      - rustatio_data:/data
      # Optional: mount a folder to auto-load torrents from
      - ${TORRENTS_DIR:-/path/to/your/torrents}:/torrents
    restart: unless-stopped
    network_mode: service:gluetun
    depends_on:
      gluetun:
        condition: service_healthy

volumes:
  rustatio_data:
```

Set your VPN provider credentials, then start it and open the web UI:

```bash
docker compose up -d
# http://localhost:8080 (or your server's IP)
```

| Variable | Description | Default |
|----------|-------------|---------|
| `PUID` / `PGID` | User and group ID used for file permissions on mounted volumes | `1000` |
| `AUTH_TOKEN` | Secret token required to access the web UI and API (generate with `openssl rand -hex 32`) | disabled |
| `PORT` | Internal server port | `8080` |
| `RUST_LOG` | Log level (`error`, `warn`, `info`, `debug`, `trace`) | `info` (`trace` in the example above) |
| `VPN_PORT_SYNC` | Follow Gluetun's forwarded port automatically (requires `VPN_PORT_FORWARDING=on`) | `on` in the example above |
| `DAEMON_ENABLED` | Set to `false` to turn the built-in admin daemon off (rules and log watcher, Daemon menu) | `true` |
| `CORS_ALLOWED_ORIGINS` | Comma-separated origins allowed to call the API from another site (`*` for any). The web UI does not need it | none |
| `ALLOWED_PATHS` | Comma-separated server folders the API may browse, import from (Grid → import folder) or archive torrents into. `/` allows the whole filesystem | `DATA_DIR` and `WATCH_DIR` |
| `TRUST_PROXY_HEADERS` | Set to `true` behind a reverse proxy so the failed-login limit uses the client address from `X-Forwarded-For` / `X-Real-IP` instead of the proxy's. Leave it off if the server is also reachable without the proxy | `false` |
| `ALLOW_QUERY_TOKEN` | Set to `true` to still accept `?token=<AUTH_TOKEN>` on the SSE endpoints (old scripts). Prefer the `Authorization` header or a stream ticket | `false` |

**Security**: `AUTH_TOKEN` is only sent in the `Authorization` header. Server-Sent Events (`/api/stream`, `/api/events`, `/api/logs`) cannot carry that header in a browser: the web UI first calls `POST /api/auth/stream-ticket` and opens the stream with `?ticket=...`, a single-use value valid 30 seconds, so the token itself never appears in a URL. Scripts can keep using the header on those endpoints. After 3 wrong tokens within a minute, an address gets `429 Too Many Requests` (with `Retry-After`) until the oldest failure is a minute old, even with the right token. Over plain HTTP the header still travels unencrypted: expose Rustatio++ outside your LAN only behind an HTTPS reverse proxy (Caddy, Traefik, nginx...).

**Watch folder**: create the host directory before starting the container (otherwise Docker creates it as root and the container can't read it), then uncomment the volume mount. New `.torrent` files are picked up automatically.

**Changing ports**: ports are published on the `gluetun` service. Change the host port there (for example `"3000:8080"`), and update the target port too if you change `PORT`.

**No VPN?** Remove the `gluetun` service and the `network_mode` line, then publish the port on `rustatio` directly. This is optional and done at your own risk.

**Sub-path behind a reverse proxy**: the web UI uses relative URLs, so it can be served under a path such as `https://example.com/rustatio/`. The proxy must strip the prefix and redirect `/rustatio` to `/rustatio/`. With Caddy:

```caddy
redir /rustatio /rustatio/
handle_path /rustatio/* {
    reverse_proxy rustatio:8080
}
```

## Statistics page

The **Statistics** entry of the left menu gives a global view of all your torrents (key figures, trackers, clients, states, top uploads, with the same colors as the grid) and checks them for anything a tracker could find suspicious. Nothing is changed until you press a **Fix** button, and a confirmation lists every torrent with its ratio, its seed time and what changes (old and new values).

**Detection tips.** Every torrent is checked against the guidelines of *Settings > Detection tips*. Each tip keeps its level (**Critical**, **Important**, **Recommended**) and its color everywhere. A tip that fails lists the torrents concerned, the problem and what the fix would change.

| Tip | Level | What is checked | Fix |
| --- | --- | --- | --- |
| Use a VPN | Critical | Cannot be verified from the app (it only shows how many torrents follow the VPN port) | None |
| Match Your History | Important | Torrents of the same announce URL use the same client, version and port (torrents with VPN port sync are left out of the port vote) | Align the minority on the majority |
| Realistic Rates | Important | Sum of the rates of the active torrents of an announce URL against your line limits (default 1 Gbps, adjustable) | Reduce every active torrent of the URL by the same percentage |
| Enable Randomization | Important | Torrents with static rates, or a random range under 5 % | Enable randomization (20 % range if none was set) |
| Use Progressive Rates | Recommended | Torrents without progressive rates, including those at 0 KB/s, or that climb although their rate is 0 | Enable progressive rates, from half of the configured rate up to it (configured rate unchanged) |
| Avoid Round Numbers | Recommended | Rates that are multiples of 5 (such as 50 or 100 KB/s) on torrents whose randomization is off or under 5 % | Lower the rate by 1 to 4 KB/s (always the same value for a torrent) |
| Match Completion State | Recommended | Torrents under 100 % that upload but never download (stuck at the same percentage) | Mark them as complete |
| Don't Overdo It | Recommended | Torrents with no stop condition, or stopping only at a ratio above the proposed one | Stop at the ratio set in *Stop ratio proposed by the fixes* (2 by default); torrents already past it would stop at once: the confirmation lists them apart and leaves them alone unless you tick the box |

**Daemon rules (prototype).** The page also checks the rules of the admin daemon, without running them: rules that contradict each other or repeat themselves at every cycle, rules that can never apply, unknown fields and settings, rules that undo the log watcher. Tags added or removed by hand are taken into account. It shows how a torrent gets into each conflict and which change of a rule solves it (each one is checked), how a torrent ends up deleted, and what the rules would do to your torrents at the next cycle. Nothing is changed.

**Undo.** Every fix can be undone for 24 hours from *Recent fixes* (kept in the browser that applied it). Settings changed again since the fix keep their newer value, and a deleted torrent cannot be brought back.

**Fix all** applies every fix in one pass, each one on top of the previous ones (so the rates are reduced last, once they are progressive and non-round). Torrents with a problem are also marked in the *Top uploaded torrents* table. The consistency check and the bandwidth table below keep their detailed view, with the same level badge.

## Languages

The whole interface (menus, settings, instances grid, statistics, watch folder, admin daemon) is translated into English, French, Spanish, German and Russian. At the first launch the language follows the browser or system language (English when it is not supported); **Settings > General > Language** lets you choose one explicitly, or go back to *Automatic*. The page reloads when the language changes. Messages written by the backend (logs, tracker errors) stay in English.

To add a language or fix a translation, edit `ui/src/lib/i18n/locales/<code>.js` (the English text is the key; plurals are written `singular|plural`, with three forms for Russian). the UI tests (`node --test "src/lib/**/*.test.js"` in `ui/`, part of the CI) check that every text of the interface is translated and that the `{placeholders}` match.

## Usage

1. **Select Torrent**: choose your `.torrent` file
2. **Configure**: pick the client to emulate, set upload/download rates, port, and other options
3. **Start**: click Start to begin announcing
4. **Monitor**: watch live statistics and performance charts
5. **Stop**: click Stop when done

## Supported Clients

| Client | Latest supported version |
|--------|--------------------------|
| uTorrent | 3.6.0 |
| qBittorrent | 5.3.2 |
| Transmission | 4.1.5 |
| Deluge | 2.2.0 |
| BitTorrent | 7.11.0 |
| rTorrent | 0.16.32 |

Each client is emulated with its proper peer ID format, User-Agent header, HTTP protocol version, and query parameter ordering; older versions remain selectable in the UI.

## Automation

Four GitHub Actions workflows keep the project up to date (`.github/workflows/`):

| Workflow | When | What it does |
|----------|------|--------------|
| `auto-update-deps.yml` | Fridays, morning | `cargo update` and `npm update` (within the allowed ranges), runs lint and tests, then opens a pull request that merges itself once the CI is green (without auto-merge if a check fails) |
| `auto-update-mise.yml` | Fridays, morning | `mise upgrade --bump` and `mise lock` (hk, actionlint, zizmor, typos, Node, Rust...), runs lint and tests, then opens a pull request that merges itself once the CI is green |
| `auto-update-clients.yml` | Fridays, morning | `scripts/update-clients.py` adds the new stable versions of qBittorrent, Transmission, Deluge and rTorrent to `clients.default.json`, aligns the table above, runs the tests, then opens a pull request that merges itself once the CI is green |
| `weekly-release.yml` | Fridays, 18:00 (Paris) | Starts a `patch` release if `main` has new commits since the last tag and its CI is green |

They need the `G_TOKEN` secret (a token allowed to push branches and create pull requests) and "Allow auto-merge" in the repository settings. Each one can also be started by hand from the Actions tab. uTorrent and BitTorrent are closed source: their versions are updated by hand.

## How It Works

1. **Torrent parsing**: reads the `.torrent` file and extracts the info hash and tracker URL
2. **Client spoofing**: generates authentic-looking peer IDs, keys, and headers for the selected client
3. **Stats simulation**: announces to the tracker with fake upload/download stats and re-announces at the tracker's interval

## Contributing

Contributions are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) for project setup and workflow.

## License

MIT License - see [LICENSE](LICENSE) for details.

## Credits

- Based on [rustatio](https://github.com/takitsu21/rustatio) by takitsu21
- Inspired by [RatioMaster.NET](https://github.com/NikolayIT/RatioMaster.NET), reimagined in Rust with a simpler cross-platform UI
- Built with [Tauri](https://tauri.app/), [Svelte 5](https://svelte.dev/), [Tailwind CSS](https://tailwindcss.com/), and [shadcn-svelte](https://www.shadcn-svelte.com/)
