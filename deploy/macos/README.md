# Mac mini + Cloudflare Tunnel Deployment

This folder sets up **Flyte** as an always-on headless server on your Mac mini exposed over HTTPS via **Cloudflare Tunnel** (`cloudflared`).

## 1. Install the Background Server (`launchd`)

Runs `SERVER_ONLY=1` on `http://127.0.0.1:3000` automatically at login and keeps it alive:

```bash
chmod +x deploy/macos/*.sh
./deploy/macos/install-server-service.sh
```

Verify health:

```bash
curl http://127.0.0.1:3000/api/health
```

## 2A. Option A — Quick Tunnel (No Domain / No Account Needed)

Great for instant testing (gives a temporary `https://*.trycloudflare.com` URL):

```bash
cloudflared tunnel --url http://127.0.0.1:3000
```

## 2B. Option B — Permanent Named Tunnel (Recommended, \$0/mo)

Requires a domain added to your free Cloudflare account (e.g. `flyte.yourdomain.com`):

1. Authenticate `cloudflared` in your browser:
   ```bash
   cloudflared tunnel login
   ```
2. Create the tunnel and route DNS:
   ```bash
   cloudflared tunnel create flyte
   cloudflared tunnel route dns flyte flyte.yourdomain.com
   ```
3. Create `~/.cloudflared/config.yml` (replace `<TUNNEL_ID>` and `flyte.yourdomain.com`):
   ```yaml
   tunnel: <TUNNEL_ID>
   credentials-file: /Users/arman/.cloudflared/<TUNNEL_ID>.json

   ingress:
     - hostname: flyte.yourdomain.com
       service: http://127.0.0.1:3000
     - service: http_status:404
   ```
4. Install `cloudflared` as a background service:
   ```bash
   sudo cloudflared service install
   # OR via Homebrew services:
   brew services start cloudflared
   ```

Your permanent HTTPS backend URL will be `https://flyte.yourdomain.com`!
