# Oracle Cloud Always-Free ARM VPS Deployment Guide

Deploy **Flyte** 24/7 with automatic Let's Encrypt **HTTPS** on an Oracle Cloud Infrastructure (OCI) **VM.Standard.A1.Flex** (Arm64 / Ampere) Always-Free instance (up to 4 OCPUs, 24 GB RAM, 200 GB storage).

---

## 1. Create the Oracle ARM Instance & Open Ports

1. Create an **Ubuntu 22.04 / 24.04 Minimal (aarch64)** instance using shape **`VM.Standard.A1.Flex`**.
2. In your OCI **VCN → Security Lists → Default Security List → Ingress Rules**, allow:
   - TCP port `80` from `0.0.0.0/0` (HTTP + Let's Encrypt ACME verification)
   - TCP port `443` from `0.0.0.0/0` (HTTPS)
   - UDP port `443` from `0.0.0.0/0` (HTTP/3 optional)

---

## 2. Prepare Ubuntu on the VPS

SSH into your Oracle instance and install Docker + open the OS firewall (`iptables` on Oracle Ubuntu images blocks 80/443 by default):

```bash
# Install Docker Engine & Compose plugin
curl -fsSL https://get.docker.com | sh
sudo usermod -aG docker $USER
newgrp docker

# Open ports 80 & 443 in Ubuntu's iptables / ufw
sudo iptables -I INPUT 6 -m state --state NEW -p tcp --dport 80 -j ACCEPT
sudo iptables -I INPUT 6 -m state --state NEW -p tcp --dport 443 -j ACCEPT
sudo iptables -I INPUT 6 -m state --state NEW -p udp --dport 443 -j ACCEPT
sudo netfilter-persistent save || true
```

---

## 3. Deploy Flyte + Caddy Automatic HTTPS

1. Clone the repository:
   ```bash
   git clone https://github.com/ArmanX-Labs/Flyte.git
   cd Flyte
   ```

2. Choose your HTTPS domain:
   - **Option A — Zero-cost instant domain using `sslip.io` (no domain purchase required):**
     Replace `1.2.3.4` with your Oracle instance's public IPv4 address:
     ```bash
     echo "FLYTE_DOMAIN=1.2.3.4.sslip.io" > .env
     ```
   - **Option B — Your own domain:**
     Point an `A` record for `flyte.yourdomain.com` to your Oracle VPS IP, then:
     ```bash
     echo "FLYTE_DOMAIN=flyte.yourdomain.com" > .env
     ```

3. Build and start the stack:
   ```bash
   docker compose up -d --build
   ```

4. Watch Caddy obtain the SSL certificate and verify health:
   ```bash
   docker compose logs -f caddy
   ```

Once ready, open **`https://<your-domain>`** on iPhone Safari (and tap **Add to Home Screen**), Android, or any browser!
