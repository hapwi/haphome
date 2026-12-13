<img src="apps/totem-ui/assets/haphome.png" width="156" alt="HapHome">

# HapHome

HapHome is a local smart home hub forked from [Totem](https://github.com/anomalyco/totem). It adds direct Nanoleaf Essentials light control, a web dashboard, routines and scenes. Leave the lights in Apple Home while setting up HapHome. No Apple Home bridge is needed for the Nanoleaf integration.

> **Experimental.** Upstream has run Philips Hue, Lutron Caseta, Insteon, Home Assistant, Weather, and Sunrise and sunset on real hardware. HapHome’s Nanoleaf support still needs testing with real bulbs.

## Install

Run the following on Linux with Rustup, Git, Python 3, a C toolchain and pkg-config installed. The first build compiles the hub and the web app and can take a while. The upstream Totem release installer does not include HapHome.

```sh
curl -fsSL https://api.github.com/repositories/1494513144/contents/get -H "Accept: application/vnd.github.raw+json" | bash
~/.haphome/bin/haphomed
```

From an existing checkout, run `./install-haphome` instead of the curl command. In another terminal, run `~/.haphome/bin/haphomed token` and open the private sign-in link. If Tailscale is connected and HTTPS is enabled, HapHome tries to start [Tailscale Serve](docs/remote-access.md) and prints a private `https://<hub>.<tailnet>.ts.net:8788` link first. You can always use `http://127.0.0.1:8788` on the hub. Keep the link, codes and tokens private. Configuration lives in `~/.config/haphome/haphome.toml` and state in `~/.local/share/haphome`.

For Matter bulbs already in Apple Home, see [native Matter sharing](docs/integrations.md#matter). For direct Nanoleaf pairing, choose **Settings → Integrations → Nanoleaf Essentials**. See [pairing instructions](docs/integrations.md#nanoleaf-essentials) for the two supported models. Test one light before adding others.

The following upstream examples use `totem`, `totemd` and `totem-mcp`. Use `~/.haphome/bin/haphome`, `~/.haphome/bin/haphomed` and `~/.haphome/bin/haphome-mcp` with this install. The original crate and protocol names remain compatible with Totem.

## Adding devices

Add, edit, disable or remove integrations from **Settings > Integrations** in the app or with `totem integrations` from a terminal. Changes apply immediately with no restart:

```sh
totem integrations found
totem integrations available
totem integrations add sun --set latitude=52.37 --set longitude=4.90
totem integrations add --found <id>
```

No hardware handy? Create a virtual switch with `totem integrations add helpers --set switches.1.name="Porch light"`, or click **Explore a demo home** on the app's Connect screen.

See [docs/adding-devices.md](docs/adding-devices.md) for app, CLI, and config-file setup, and [docs/integrations.md](docs/integrations.md) for every integration.

## Popular integrations

| Integration | What it connects | You need |
| --- | --- | --- |
| Google Cast | Google Cast speakers and screens | Each device's address |
| MQTT | Devices that report through an MQTT broker | The broker's address, user name and password |
| Matter | Matter devices | Built-in controller with a vault and trust roots, or a Matter server |
| Tuya | Tuya plugs, switches and lights on your network | Each device's address, ID and local key |
| ESPHome | A device running ESPHome | Its address and encryption key |
| Shelly | Shelly switches, plugs and meters | Each device's address, and its password if set |
| Zigbee | Zigbee devices through Zigbee2MQTT | Zigbee2MQTT and its MQTT broker |
| Smart TVs | LG, Samsung, Sony and Roku TVs | Each TV's address and brand |
| Apple Home | This hub's devices in the Home app | An iPhone, iPad or Mac on the same network |
| Sonos | Sonos speakers | Each speaker's address and `RINCON_` ID |
| Apple TV | Apple TV | Each device's address |
| Philips Hue | Lights and sensors on a Hue bridge | The bridge's address |
| HomeKit accessories | A HomeKit accessory on your network | Its address, port and 8-digit code |
| TP-Link Kasa and Tapo | TP-Link plugs, power strips, switches and bulbs | Each device's address; for Tapo, the TP-Link account |
| Z-Wave | Z-Wave devices through a Z-Wave JS server | Z-Wave JS server and its address |

All 54 integrations, with examples and setup notes, are in [docs/integrations.md](docs/integrations.md).

## Using it

- **Devices and rooms.** Home organizes devices by room with plain-language state and controls. From a terminal, address devices by name or `Room/Name` (`totem on "porch light"`, `totem set "ceiling lamp" brightness 40`). See [docs/rooms.md](docs/rooms.md).
- **Routines and scenes.** Create automations as plain sentences in the app or CLI:

  ```sh
  totem routines add "At sunset, turn on the porch light"
  ```

  Routines parse and run locally on the hub with no cloud service or language model, and **Routines > Test** replays recent home activity without touching real devices. Save and restore device states as scenes with `totem scenes save "Evening"` and `totem scenes activate evening`. See [docs/routines-and-scenes.md](docs/routines-and-scenes.md).
- **Apple Home Bridge.** Enable the bridge with `totem integrations add homekit` (or in **Settings > Integrations**), then run `totem integrations apple-home` to print the pairing code and QR code for Apple's Home app. See [docs/apple-home.md](docs/apple-home.md).
- **MCP server and events (`totem-mcp`).** Connect OpenCode, Claude Code, Codex, Cursor, or any MCP client with a scoped `agent` token:

  ```sh
  totemd access mint --id /principals/assistant --role agent --name "Assistant"
  ```

  `totem-mcp` exposes your devices, rooms, routines, scenes, approvals, and live MCP events using `TOTEM_AGENT_TOKEN`. Assistants can inspect the home and control everyday devices (up to 30 actions per minute), never use the hub's root token, cannot unlock doors or change the alarm, and can never approve a pending request. See [docs/api.md](docs/api.md).

<details><summary>MCP client config for totem-mcp</summary>

```json
{
  "mcpServers": {
    "totem": {
      "command": "totem-mcp",
      "env": {
        "TOTEM_AGENT_TOKEN": "<token from totemd access mint --role agent>"
      }
    }
  }
}
```

</details>

- **Approvals.** Requests to unlock doors, open garage doors, move covers, open valves, or change the alarm from routines, `family` tokens, or Apple Home wait in Home and `totem approvals` until you allow or deny them. Unanswered requests expire.
- **Backups.** Create an encrypted archive while the hub is running:

  ```sh
  totemd backup create --passphrase-stdin --output ~/totem-backups/home.totembak
  ```

  Verify archives with `totemd backup verify --passphrase-stdin --archive <file>`. See [docs/backup-and-restore.md](docs/backup-and-restore.md).

### Commands

| Command | What it does |
| --- | --- |
| `totem status` | Hub version, integration health and anything needing attention |
| `totem devices [--room <room>]`, `totem rooms` | Devices with their state, and rooms with device counts |
| `totem rooms add`, `rename`, `remove`; `totem devices move`, `rename` | Manage rooms and device names ([docs/rooms.md](docs/rooms.md)) |
| `totem on`, `off`, `toggle <device>` | Switch a device on, off or toggle it |
| `totem set <device> <setting> <value>` | Set brightness, temperature, position, volume, speed or color-temp |
| `totem lock`, `unlock`, `open`, `close <device>` | Locks, garage doors, shades, blinds and valves |
| `totem arm home\|away\|night`, `totem disarm` | Arm or disarm the alarm |
| `totem routines`, `add`, `run`, `on`, `off`, `remove` | Manage and run routines |
| `totem scenes`, `save`, `activate`, `rename` | List, save, activate or rename scenes |
| `totem approvals`, `allow <id>`, `deny <id>` | Review pending approval requests |
| `totem integrations`, `found`, `available`, `add`, `continue`, `change`, `off`, `on`, `remove`, `apple-home` | Manage integrations and show the Apple Home pairing code |
| `totem watch [--room <room>]` | Stream live events from your home |

Add `--json` to any `totem` command for machine-readable output. On another computer, pass `--url` and `--token` (or set `TOTEM_URL` and `TOTEM_TOKEN`).

<details><summary>Hub administration (totemd) and exit codes</summary>

| Command | What it does |
| --- | --- |
| `totemd` / `totemd run` | Start the hub |
| `totemd init --output <path>` | Write a starter configuration without starting the hub |
| `totemd check` | Validate config, print resolved paths, and list integrations that will start |
| `totemd token` | Print the hub's access token and a one-click sign-in link |
| `totemd homekit` | Print the Apple Home pairing code and QR code |
| `totemd backup create\|list\|verify\|restore` | Manage encrypted backups |
| `totemd vault seal-secret\|list` | Store or list device secrets in the encrypted vault |
| `totemd access mint\|list\|revoke` | Create, list or revoke tokens for family members, guests and assistants |

`totem` exit codes: `0` done, `1` failed, `2` usage or ambiguous name, `3` cannot reach the hub, `4` not signed in or not allowed, `5` not found. Full reference in [docs/cli.md](docs/cli.md).

</details>

## Security

- **Network access.** `haphomed` listens on `127.0.0.1:8788` and tries to share it over HTTPS with permitted tailnet devices. Run `HAPHOME_TAILSCALE=off ~/.haphome/bin/haphomed` to skip automatic sharing. See [remote access](docs/remote-access.md) for details.
- **Scoped access and approvals.** Mint separate tokens for `family`, `guest`, `agent`, or `admin` roles with `totemd access mint`. Sensitive actions from routines, family members, or Apple Home require approval; `guest` and `agent` tokens cannot perform or approve them.
- **Host and network boundaries.** The hub refuses unknown `Host` headers (add custom LAN or proxy names to `allowed_hosts`), isolates each integration to its configured addresses, and stores device credentials in an encrypted vault (`vault.bin`).

Full details in [docs/security.md](docs/security.md).

## Troubleshooting

- **Check health and config:** `totem status`, `totem integrations`, and `totemd check`.
- **Logs:** terminal stdout when run directly, `~/Library/Logs/totem/totemd.log` on macOS login agent, `journalctl -u totem -f` on systemd, or `docker compose logs -f totem` in Docker. Set `log_level = "debug"` under `[daemon]` for verbose output.
- **Web app not installed:** run `totemd check` to see the folder the hub checked, verify `share/totem/ui` from the release archive is present, or set `ui_dir` under `[daemon]`.
- **Invalid access token:** run `totemd token` on the hub machine and open the new sign-in link.
- **Cannot reach from a phone?** Check that Tailscale is connected on both devices and the hub printed an HTTPS address. See [remote access](docs/remote-access.md).
- **Slow web app over plain HTTP (especially Safari):** non-localhost plain HTTP disables WebGPU; Totem falls back to WebGL2, which needs hardware acceleration enabled (or serve over HTTPS for WebGPU).

See [docs/troubleshooting.md](docs/troubleshooting.md) for full diagnostics and [docs/README.md](docs/README.md) for the complete user guide.

## License

MIT or Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)). Report security issues privately via [SECURITY.md](SECURITY.md). Release notes are in [CHANGELOG.md](CHANGELOG.md).
