# Remote access

## Tailscale on HapHome

Start `~/.haphome/bin/haphomed` with the default listener on `127.0.0.1:8788`.
When the local Tailscale CLI reports a connected device with a MagicDNS name enabled
for HTTPS, HapHome tries to run [Tailscale Serve](https://tailscale.com/kb/1242/tailscale-serve)
on port 8788. It checks for a dedicated private route to this hub before printing a link.
Only this hostname and port are added to the hub’s in-memory list of allowed names.

1. Connect the phone or computer to the same tailnet. Its access rules must allow TCP port 8788 on the hub.
2. On the hub, run `~/.haphome/bin/haphomed token`. Open the HTTPS sign-in link on your own device. Keep the link private because it grants control of your home.
3. In the desktop app, enter the full hub hostname, such as `hub.example.ts.net`, and paste the token separately. The app supplies HTTPS and port 8788 and remembers the address after a successful connection.

The dashboard stays on the tailnet. HapHome never requests Funnel. As with other
[Tailscale HTTPS certificates](https://tailscale.com/kb/1153/enabling-https), the device’s
full DNS name can appear in public certificate transparency logs.

If you only see the local link, check `tailscale status`, HTTPS availability, Serve permissions
and `tailscale serve status`, then restart the hub. HapHome leaves other routes alone.
It stops its own Serve process at normal shutdown. A matching route you set up separately
remains under your control. To skip automatic Serve, start the hub with
`HAPHOME_TAILSCALE=off ~/.haphome/bin/haphomed`. This does not disable existing proxies.

## Other options

For a custom listener or a machine without Tailscale, you can use:

- **A VPN into your home network.** Many routers have one built in. Connect your phone to it and
  open the hub's address on your home network, as if you were at home. This is the simplest and
  safest choice.
- **A reverse proxy with HTTPS** that you run on a machine you trust, in front of the hub's port
  8788. The hub itself speaks plain HTTP, so never expose port 8788 to the internet directly.

Either way, the app still needs an access token, and every token keeps the limits of its role
(see [Security in plain words](security.md)).

## Behind a reverse proxy

The hub answers only to names it knows (see
[Which names the hub answers to](security.md#which-names-the-hub-answers-to)), and refuses
changes sent from pages on any other name. Behind a proxy that means:

- **List the name people type.** If the app is opened at `https://hub.example.com`, add it:

  ```toml
  [daemon]
  allowed_hosts = ["hub.example.com"]
  ```

  This is needed whether or not the proxy passes that name on. When it does (Caddy does by
  default; nginx with `proxy_set_header Host $host;`), the hub checks the name itself. When the
  proxy sends its own name for the hub instead, such as `127.0.0.1:8788`, every request looks
  local to the hub, and the listed name is still what lets the app's own changes through: the
  browser marks each change with the page's address, and the hub compares it with this list.
- **The proxy answers the outside world.** Make it serve only your name, and refuse requests
  for any other. A proxy that forwards whatever name it is sent, while rewriting it to
  `127.0.0.1`, would undo the hub's own check.
- **The proxy does the HTTPS.** The hub speaks plain HTTP. Run the proxy on the same machine, or
  keep the hop between them on a network you trust, and keep `bind_addr` on `127.0.0.1` when
  they share a machine.
- **Leave the hub's headers alone.** The hub sends its own framing, content security and
  caching headers. Do not add CORS headers such as `Access-Control-Allow-Origin` in the proxy:
  they would let other websites read your hub's answers.
- **Event streams stay open.** The app keeps one live connection for updates. Turn off response
  buffering for `/v1/events` (in nginx, `proxy_buffering off;`) and allow long reads.
- **The hub's limits still apply.** Every request through the proxy arrives on the proxy's
  connections, which count towards the hub's limit of 512 open connections.

## How the opt-in relay works

The Totem source also contains a relay (`crates/totem-relay`) for reaching a hub from outside
without opening a port. The hub you install does not include it, so you cannot turn it on. This is
how it works, so you know what it would and would not do:

- **Off unless you turn it on.** The hub would make no relay connection by default, and every
  person's remote access would be off until an admin allowed it for that person.
- **The hub dials out.** Your hub keeps one outgoing connection to a relay server that you host.
  Your phone connects to the same relay, which passes messages between the two. Nothing in your
  home accepts incoming connections.
- **End-to-end encrypted.** The phone and the hub encrypt everything between themselves. The relay
  cannot read your commands or your devices' states. It does see when you connect, from where, and
  how much you send.
- **Same rules as at home.** A request through the relay is checked against the same access
  token and role as one made in your living room.
- **Invites.** An admin can invite a family member with a single-use link or QR code that expires.
